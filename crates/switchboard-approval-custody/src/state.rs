//! Single-authority custody state, capacity accounting, and type conversions.

use std::collections::{HashMap, VecDeque};

use approval_request_protocol::{ProviderHolder, ProviderStopCause, Raise, RegisterRunRequest};
use switchboard_approval_holder::waiting_request::{
    LocalNegative, ProviderReply, RaiseRefusal, WaitState, WriterOutcome,
};
use switchboard_approval_ports::{
    CustodyApprovalValues, LocalApprovalRefusal, LocalSessionBindingId, ProviderAskOffer,
    ReplyHandoverKind, ReplyKind, ReplySubmissionKind, ReplyableStopCause, TerminalRaiseRefusal,
    WaitingRequestId,
};
use switchboard_run_gate::{CallAttempt, CallKey, LinkAttempt, RunAuthority, RunGateState};
use workspace_ids::{ApprovalRequestId, CentralSessionId};

use crate::wait_log::{WaitLogClose, WaitLogLink};

/// Maximum outstanding approval waits per Router run (mirrors Central's admission cap).
pub const MAX_OUTSTANDING_WAITS: usize = 256;

const MAX_RETAINED_CONFLICTS: usize = 256;

pub(crate) struct WaitEntry<Connection> {
    pub(crate) wait: WaitState<WaitingRequestId, Connection>,
    pub(crate) request_id: Option<ApprovalRequestId>,
    pub(crate) writer_started: bool,
    pub(crate) local_refusal_override: Option<LocalApprovalRefusal>,
    pub(crate) raise_retry: crate::approval_retry::CallRetry<Connection>,
    pub(crate) stop_retry: crate::approval_retry::CallRetry<Connection>,
    pub(crate) durability: WaitDurability,
    /// The turn and item the wait's log records name; set once it is to be forced.
    pub(crate) log_link: Option<WaitLogLink>,
}

impl<Connection> WaitEntry<Connection> {
    pub(crate) fn new(
        wait: WaitState<WaitingRequestId, Connection>,
        request_id: Option<ApprovalRequestId>,
        local_refusal_override: Option<LocalApprovalRefusal>,
    ) -> Self {
        Self {
            wait,
            request_id,
            writer_started: false,
            local_refusal_override,
            raise_retry: crate::approval_retry::CallRetry::Ready,
            stop_retry: crate::approval_retry::CallRetry::Ready,
            durability: WaitDurability::NeverForwarded,
            log_link: None,
        }
    }

    /// A wait that will be forwarded to Central: its log record is forced first (R49).
    pub(crate) fn awaiting_force(mut self, link: WaitLogLink) -> Self {
        self.durability = WaitDurability::PendingForce;
        self.log_link = Some(link);
        self
    }

    pub(crate) const fn may_reach_link(&self) -> bool {
        matches!(self.durability, WaitDurability::Forced { .. })
    }
}

/// Whether the session log holds this wait's record yet. Nothing about a wait reaches the
/// link unless its record is `Forced`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum WaitDurability {
    /// Never forwarded (refused or stopped before a raise); nothing is forced for it.
    NeverForwarded,
    /// The forced write is in flight, including a commit being matched by its exact record.
    PendingForce,
    Forced {
        durable_ref: String,
    },
}

/// A wait whose log record custody asked the log to force, outside its lock.
pub(crate) struct DueWaitForce<Association> {
    pub(crate) waiting_request: WaitingRequestId,
    pub(crate) private_ref: ApprovalRequestId,
    pub(crate) session: Association,
    pub(crate) link: WaitLogLink,
    pub(crate) router_run: workspace_ids::RouterRunId,
}

pub(crate) enum PendingWireCommand<Enrollment, Connection> {
    Register {
        authority: RunAuthority<Enrollment>,
        call: CallKey<Connection>,
        request: RegisterRunRequest,
    },
    /// Deferred publish intent stepped and dispatched atomically under custody's lock so
    /// `LinkDispatch::CapacityFull` rolls back before any phantom attempt is committed.
    PublishWait {
        waiting_request: WaitingRequestId,
    },
    RetireConnection {
        link: LinkAttempt<Connection>,
    },
}

pub(crate) struct ActiveRun<Enrollment, Connection> {
    pub(crate) authority: RunAuthority<Enrollment>,
    pub(crate) gate: RunGateState<Enrollment, Connection>,
}

pub(crate) struct AwaitingRunAsk<Association> {
    pub(crate) waiting_request: WaitingRequestId,
    pub(crate) request_id: ApprovalRequestId,
    pub(crate) central_session_id: CentralSessionId,
    pub(crate) offer: ProviderAskOffer,
    pub(crate) session: Association,
    pub(crate) link: WaitLogLink,
}

pub(crate) struct CustodyState<Enrollment, Connection, Association> {
    pub(crate) run: Option<ActiveRun<Enrollment, Connection>>,
    pub(crate) awaiting_run: Vec<AwaitingRunAsk<Association>>,
    pub(crate) bindings: HashMap<LocalSessionBindingId, Association>,
    pub(crate) waits: HashMap<WaitingRequestId, WaitEntry<Connection>>,
    pub(crate) wait_order: VecDeque<WaitingRequestId>,
    pub(crate) by_request_id: HashMap<ApprovalRequestId, WaitingRequestId>,
    pub(crate) next_call_attempt: u64,
    pub(crate) conflicts: VecDeque<crate::RecordedEndingConflict>,
    /// Log forces to start once the lock is released (R49).
    pub(crate) forces_due: Vec<DueWaitForce<Association>>,
    /// Forced waits that ended; their close is recorded once the lock is released.
    pub(crate) closes_due: Vec<WaitLogClose>,
    /// Waits that ended while their open-force was still in flight. If the open lands, its
    /// close is owed (R49); if it was not saved, nothing is.
    pub(crate) ended_before_forced: HashMap<WaitingRequestId, WaitLogClose>,
}

impl<Enrollment: Clone + Eq, Connection: Clone + Eq, Association>
    CustodyState<Enrollment, Connection, Association>
{
    pub(crate) fn new(authority: RunAuthority<Enrollment>) -> Self {
        Self {
            run: Some(ActiveRun {
                gate: RunGateState::new(authority.clone()),
                authority,
            }),
            awaiting_run: Vec::new(),
            bindings: HashMap::new(),
            waits: HashMap::new(),
            wait_order: VecDeque::new(),
            by_request_id: HashMap::new(),
            next_call_attempt: 1,
            conflicts: VecDeque::new(),
            forces_due: Vec::new(),
            closes_due: Vec::new(),
            ended_before_forced: HashMap::new(),
        }
    }

    pub(crate) fn awaiting_authority() -> Self {
        Self {
            run: None,
            awaiting_run: Vec::new(),
            bindings: HashMap::new(),
            waits: HashMap::new(),
            wait_order: VecDeque::new(),
            by_request_id: HashMap::new(),
            next_call_attempt: 1,
            conflicts: VecDeque::new(),
            forces_due: Vec::new(),
            closes_due: Vec::new(),
            ended_before_forced: HashMap::new(),
        }
    }

    pub(crate) fn peek_call_key(&self, link: LinkAttempt<Connection>) -> CallKey<Connection> {
        CallKey {
            link,
            attempt: CallAttempt::new(self.next_call_attempt),
        }
    }

    pub(crate) fn advance_call_attempt(&mut self) {
        self.next_call_attempt = self.next_call_attempt.saturating_add(1);
    }

    pub(crate) fn outstanding_count(&self) -> usize {
        self.waits
            .values()
            .filter(|entry| entry.wait.holds_place())
            .count()
            + self.awaiting_run.len()
    }

    pub(crate) fn insert_wait(
        &mut self,
        waiting_request: WaitingRequestId,
        entry: WaitEntry<Connection>,
    ) {
        if let Some(request_id) = entry.request_id.clone() {
            self.by_request_id
                .insert(request_id, waiting_request.clone());
        }
        self.wait_order.push_back(waiting_request.clone());
        self.waits.insert(waiting_request, entry);
    }

    pub(crate) fn prune_if_forgettable(&mut self, waiting_request: &WaitingRequestId) {
        let should_remove = self
            .waits
            .get(waiting_request)
            .is_some_and(|entry| entry.wait.may_be_forgotten());
        if should_remove && let Some(removed) = self.waits.remove(waiting_request) {
            if let Some(request_id) = removed.request_id {
                self.by_request_id.remove(&request_id);
                if let Some(link) = removed.log_link {
                    let close = WaitLogClose {
                        private_ref: request_id,
                        link,
                    };
                    match removed.durability {
                        WaitDurability::Forced { .. } => self.closes_due.push(close),
                        // The open may still land; its answer decides whether a close is owed.
                        WaitDurability::PendingForce => {
                            self.ended_before_forced
                                .insert(waiting_request.clone(), close);
                        }
                        WaitDurability::NeverForwarded => {}
                    }
                }
            }
            self.wait_order.retain(|id| id != waiting_request);
        }
    }

    pub(crate) fn record_conflict(&mut self, conflict: crate::RecordedEndingConflict) {
        if self.conflicts.len() >= MAX_RETAINED_CONFLICTS {
            self.conflicts.pop_front();
        }
        let kind = self
            .by_request_id
            .get(&conflict.request_id)
            .and_then(|id| self.waits.get(id))
            .map_or("none claimed", |entry| entry.wait.claimed_ending_kind());
        tracing::error!(request_id = %conflict.request_id, kind, "conflicting approval ending");
        self.conflicts.push_back(conflict);
    }
}

pub(crate) fn build_raise(
    request_id: ApprovalRequestId,
    session_id: CentralSessionId,
    router_run: workspace_ids::RouterRunId,
    offer: ProviderAskOffer,
) -> Raise {
    let holder = ProviderHolder {
        session_id,
        router_run,
    };
    match offer {
        ProviderAskOffer::ProviderApproval { offer } => Raise::ProviderApproval {
            request_id,
            holder,
            offer,
        },
        ProviderAskOffer::ToolRequest { offer } => Raise::ToolRequest {
            request_id,
            holder,
            offer,
        },
        ProviderAskOffer::ProviderQuestion { offer } => Raise::ProviderQuestion {
            request_id,
            holder,
            offer,
        },
    }
}

pub(crate) fn reply_kind_from_provider_reply(
    values: &CustodyApprovalValues,
    reply: ProviderReply,
    local_refusal_override: Option<LocalApprovalRefusal>,
) -> Option<ReplyKind> {
    match reply {
        ProviderReply::CentralEnding(ending) => Some(values.central_reply_kind(ending)),
        ProviderReply::LocalNegative(negative) => {
            if let (LocalNegative::SessionNotBound, Some(override_refusal)) =
                (&negative, local_refusal_override)
            {
                return Some(ReplyKind::LocalRefusal(override_refusal));
            }
            local_negative_to_refusal(negative).map(ReplyKind::LocalRefusal)
        }
    }
}

fn local_negative_to_refusal(negative: LocalNegative) -> Option<LocalApprovalRefusal> {
    match negative {
        LocalNegative::SessionNotBound => Some(LocalApprovalRefusal::UnknownCentralSession),
        LocalNegative::HolderAtCapacity => Some(LocalApprovalRefusal::NoRoom),
        LocalNegative::Stopped(cause) => match cause {
            ProviderStopCause::TurnStopped => Some(LocalApprovalRefusal::WaitStopped(
                ReplyableStopCause::TurnStopped,
            )),
            ProviderStopCause::SessionClosed => Some(LocalApprovalRefusal::WaitStopped(
                ReplyableStopCause::SessionClosed,
            )),
            ProviderStopCause::AskReplaced => Some(LocalApprovalRefusal::WaitStopped(
                ReplyableStopCause::AskReplaced,
            )),
            ProviderStopCause::AskWithdrawn
            | ProviderStopCause::ProviderConnectionLost
            | ProviderStopCause::HolderRefusedLocally => None,
        },
        LocalNegative::RaiseRefused(refusal) => {
            Some(LocalApprovalRefusal::RaiseRefused(match refusal {
                RaiseRefusal::InvalidCall => TerminalRaiseRefusal::InvalidCall,
                RaiseRefusal::AlreadyStopped => TerminalRaiseRefusal::AlreadyStopped,
                RaiseRefusal::AlreadyEnded(ending) => TerminalRaiseRefusal::AlreadyEnded(ending),
                RaiseRefusal::SessionEnded => TerminalRaiseRefusal::SessionEnded,
                RaiseRefusal::ContentsDiffer => TerminalRaiseRefusal::ContentsDiffer,
                RaiseRefusal::TooManyOutstanding => TerminalRaiseRefusal::TooManyOutstanding,
            }))
        }
    }
}

pub(crate) const fn submission_to_writer_outcome(kind: ReplySubmissionKind) -> WriterOutcome {
    match kind {
        ReplySubmissionKind::SlotGoneBeforeSubmission
        | ReplySubmissionKind::Handover(ReplyHandoverKind::NotHandedOver) => {
            WriterOutcome::NotSubmitted
        }
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection) => {
            WriterOutcome::WriteReturned
        }
        ReplySubmissionKind::Handover(ReplyHandoverKind::CannotTell) => {
            WriterOutcome::OutcomeUnknown
        }
    }
}
