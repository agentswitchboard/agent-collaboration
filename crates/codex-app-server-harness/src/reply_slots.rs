//! The holder claims each reply once. Neither a revoked nor a withdrawn slot can grant.
use crate::machines::RequestState;
use approval_request_protocol::{ApprovalOffer, HolderEnding, QuestionAnswer, QuestionOffer};
use serde_json::Value;
use std::collections::BTreeMap;
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use switchboard_approval_ports::{
    ApprovalCustodyPort, ApprovalHarnessPort, ApprovalScope, ApprovalToolCallId, ApprovalTurnId,
    HarnessApprovalValues, LocalSessionBindingId, MacWaitCause, ProviderAskEnding,
    ProviderAskOffer, ReplyHandoverKind, ReplyKind, ReplySubmissionKind, ReplySubmissionOutcome,
    StartedReplySubmission, UnstartedWaitRelease, WaitBindingRevocation, WaitReleaseKind,
    WaitReleaseOutcome, WaitingRequestId,
};
use switchboard_harness_approval_custody::{
    ConnectionApprovalScopeHandle, approval_response_barrier::PermissionResponseGuard,
};
use switchboard_harness_contracts::{ExactTurn, OwnerIncarnation, SessionGeneration, TurnId};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// A reader retains the id and decision across socket changes for this thread.
pub(crate) struct Pending {
    pub(crate) state: RequestState,
    pub(crate) wait: Option<WaitingRequestId>,
    pub(crate) withdrawn: CancellationToken,
    pub(crate) method: &'static str,
    pub(crate) params: Value,
}
pub(crate) struct Requests {
    pub(crate) entries: BTreeMap<String, Pending>,
    pub(crate) sender: mpsc::UnboundedSender<NativeReply>,
    pub answers: mpsc::UnboundedReceiver<NativeReply>,
}
impl Default for Requests {
    fn default() -> Self {
        let (sender, answers) = mpsc::unbounded_channel();
        Self {
            entries: BTreeMap::new(),
            sender,
            answers,
        }
    }
}

/// Only an answer matching this offer can produce a successful native response.
pub struct NativeAnswerTable {
    pub(super) offer: ProviderAskOffer,
    pub(super) encode: AnswerEncoder,
}

type AnswerEncoder = Box<dyn FnOnce(ReplyKind) -> Option<Value> + Send>;

impl NativeAnswerTable {
    pub fn approval(offer: ApprovalOffer, responses: Vec<Value>) -> Option<Self> {
        let options = offer.options().as_slice();
        if options.len() != responses.len() {
            return None;
        }
        let choices: Vec<_> = options
            .iter()
            .map(|option| option.id.clone())
            .zip(responses)
            .collect();
        Some(Self {
            offer: ProviderAskOffer::ProviderApproval { offer },
            encode: Box::new(move |reply| {
                let ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
                    ending: HolderEnding::Decided { answer, .. },
                }) = reply
                else {
                    return None;
                };
                choices
                    .into_iter()
                    .find_map(|(id, value)| (id == answer).then_some(value))
            }),
        })
    }

    pub fn question(
        offer: QuestionOffer,
        encode: impl FnOnce(QuestionAnswer) -> Option<Value> + Send + 'static,
    ) -> Self {
        Self {
            offer: ProviderAskOffer::ProviderQuestion { offer },
            encode: Box::new(move |reply| {
                let ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
                    ending: HolderEnding::Decided { answer, .. },
                }) = reply
                else {
                    return None;
                };
                encode(answer)
            }),
        }
    }
}

pub(crate) struct NativeReply {
    pub id: Value,
    pub result: Option<Value>,
    pub guard: PermissionResponseGuard,
}
struct ReplySlot {
    session: String,
    turn: ExactTurn,
    id: Value,
    encode: AnswerEncoder,
    sender: mpsc::UnboundedSender<NativeReply>,
    guard: PermissionResponseGuard,
    revoked: bool,
}
pub struct CodexApprovalHarness {
    // Custody can synchronously call back into slots while an admission is in progress.
    admission_order: Mutex<()>,
    values: Arc<HarnessApprovalValues>,
    slots: Mutex<HashMap<WaitingRequestId, ReplySlot>>,
}
impl CodexApprovalHarness {
    pub fn new(values: Arc<HarnessApprovalValues>) -> Self {
        Self {
            admission_order: Mutex::new(()),
            values,
            slots: Mutex::default(),
        }
    }
    fn slots(&self) -> MutexGuard<'_, HashMap<WaitingRequestId, ReplySlot>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
impl ApprovalHarnessPort for CodexApprovalHarness {
    fn submit_started_reply(&self, submission: StartedReplySubmission) -> ReplySubmissionOutcome {
        let (wait, reply) = submission.into_parts();
        let mut slots = self.slots();
        let slot = match slots.entry(wait) {
            Entry::Occupied(entry) if !entry.get().revoked => entry.remove(),
            _ => {
                return self
                    .values
                    .reply_submission_outcome(ReplySubmissionKind::SlotGoneBeforeSubmission);
            }
        };
        let result = (slot.encode)(reply.into_kind());
        let sent = slot.sender.send(NativeReply {
            id: slot.id,
            result,
            guard: slot.guard,
        });
        let handover = if sent.is_ok() {
            ReplyHandoverKind::HandedToConnection
        } else {
            ReplyHandoverKind::NotHandedOver
        };
        self.values
            .reply_submission_outcome(ReplySubmissionKind::Handover(handover))
    }
    fn revoke_wait_binding(&self, revocation: WaitBindingRevocation) {
        if let Some(slot) = self.slots().get_mut(revocation.waiting_request()) {
            slot.revoked = true;
        }
    }

    fn release_unstarted_wait(&self, release: UnstartedWaitRelease) -> WaitReleaseOutcome {
        let outcome = if self.slots().remove(release.waiting_request()).is_some() {
            WaitReleaseKind::ReleasedWithoutReply
        } else {
            WaitReleaseKind::AlreadyGone
        };
        self.values.wait_release_outcome(outcome)
    }
}

#[derive(Clone)]
pub struct CodexScope {
    pub harness: Arc<CodexApprovalHarness>,
    pub custody: Arc<dyn ApprovalCustodyPort + Send + Sync>,
    pub binding: LocalSessionBindingId,
    pub owner: OwnerIncarnation,
}
pub(crate) struct Admission {
    pub session: String,
    pub turn: ExactTurn,
    pub id: Value,
    pub nonce: workspace_ids::RequestId,
    pub table: NativeAnswerTable,
    pub tool: Option<ApprovalToolCallId>,
    pub guard: PermissionResponseGuard,
    pub sender: mpsc::UnboundedSender<NativeReply>,
}
impl CodexScope {
    pub(crate) fn admit(&self, ask: Admission) -> Option<WaitingRequestId> {
        let _ordered = crate::lock(&self.harness.admission_order);
        if self.owner != ask.turn.run.incarnation || !ask.guard.scope_is_active() {
            return None;
        }
        let scope = ApprovalScope::from_admitted_turn(
            self.binding.clone(),
            std::num::NonZeroU64::new(ask.turn.run.generation.number())?,
            ApprovalTurnId::parse(&ask.turn.turn.0.to_string()).ok()?,
        );
        let values = &self.harness.values;
        let message = match ask.tool {
            Some(tool) => values.admitted_tool_ask(scope, ask.nonce, ask.table.offer, tool),
            None => values.admitted_ask(scope, ask.nonce, ask.table.offer),
        };
        let wait = message.waiting_request().clone();
        let mut slots = self.harness.slots();
        if slots.contains_key(&wait) || !ask.guard.scope_is_active() {
            return None;
        }
        slots.insert(
            wait.clone(),
            ReplySlot {
                session: ask.session,
                turn: ask.turn,
                id: ask.id,
                encode: ask.table.encode,
                sender: ask.sender,
                guard: ask.guard,
                revoked: false,
            },
        );
        drop(slots);
        self.custody.admit_ask(message);
        Some(wait)
    }
    pub(crate) fn resolved(&self, wait: WaitingRequestId) {
        let _ordered = crate::lock(&self.harness.admission_order);
        if self.harness.slots().remove(&wait).is_some() {
            self.custody.wait_ended(
                self.harness
                    .values
                    .wait_ended(wait, MacWaitCause::AgentAskWithdrawn),
            )
        }
    }
    fn end(&self, filter: impl Fn(&ReplySlot) -> bool, cause: Option<MacWaitCause>) {
        let _ordered = crate::lock(&self.harness.admission_order);
        let waits: Vec<_> = self
            .harness
            .slots()
            .iter_mut()
            .filter(|(_, s)| s.turn.run.incarnation == self.owner && filter(s))
            .map(|(id, s)| {
                s.revoked = true;
                id.clone()
            })
            .collect();
        for wait in waits {
            match cause {
                Some(reason) => self
                    .custody
                    .wait_ended(self.harness.values.wait_ended(wait, reason)),
                None => self
                    .custody
                    .reply_handle_unavailable(self.harness.values.reply_handle_unavailable(wait)),
            }
        }
    }
}
impl ConnectionApprovalScopeHandle for CodexScope {
    fn emit_session_closed(
        &self,
        session: &str,
        inc: Option<OwnerIncarnation>,
        generation: Option<SessionGeneration>,
    ) {
        self.end(
            |s| {
                s.session == session
                    && inc.is_none_or(|i| i == s.turn.run.incarnation)
                    && generation.is_none_or(|g| g == s.turn.run.generation)
            },
            Some(MacWaitCause::SessionClosed),
        )
    }
    fn emit_connection_lost(&self) {
        self.end(|_| true, Some(MacWaitCause::AgentConnectionLost))
    }
    fn emit_reply_handle_unavailable_for_run(
        &self,
        session: &str,
        inc: OwnerIncarnation,
        generation: SessionGeneration,
    ) {
        self.end(
            |s| {
                s.session == session
                    && s.turn.run.incarnation == inc
                    && s.turn.run.generation == generation
            },
            None,
        )
    }
    fn emit_turn_stopped(
        &self,
        session: &str,
        inc: OwnerIncarnation,
        generation: SessionGeneration,
        turn: TurnId,
    ) {
        self.end(
            |s| {
                s.session == session
                    && s.turn.run.incarnation == inc
                    && s.turn.run.generation == generation
                    && s.turn.turn == turn
            },
            Some(MacWaitCause::TurnStopRequested),
        )
    }
}
