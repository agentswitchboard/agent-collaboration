//! One record owns the native request, its responder, and any decision awaiting confirmation.
use crate::session::session_machines::{PendingServerRequestMachine, RequestEvent, RequestState};
use approval_request_protocol::{ApprovalOffer, HolderEnding, QuestionAnswer, QuestionOffer};
use serde_json::Value;
use state_machine_core::StateMachine;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalCustodyPort, ApprovalHarnessPort, ApprovalScope, ApprovalToolCallId,
    ApprovalTurnId, HarnessApprovalValues, LocalSessionBindingId, MacWaitCause, ProviderAskEnding,
    ProviderAskOffer, ReplyHandoverKind, ReplyKind, ReplySubmissionKind, ReplySubmissionOutcome,
    StartedReplySubmission, UnstartedWaitRelease, WaitBindingRevocation, WaitReleaseKind,
    WaitReleaseOutcome, WaitingRequestId,
};
use switchboard_harness_approval_custody::{
    ConnectionApprovalScopeHandle,
    approval_response_barrier::{PermissionResponseGuard, ResponseCommitDisposition},
};
use switchboard_harness_contracts::{
    ExactTurn, OwnerIncarnation, SessionGeneration, TransportRun, TurnId,
};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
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

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct RequestKey {
    pub run: TransportRun,
    pub epoch: Uuid,
    pub id: Value,
}
pub(crate) struct NativeRequest {
    pub key: RequestKey,
    pub method: &'static str,
    pub params: Value,
    pub refusal: Value,
}
enum Phase {
    Open(AnswerEncoder),
    Decided { result: Value, sent: bool },
}
// Held callbacks reserve from the same budget as open and decided records.
pub(crate) const REQUEST_LIMIT: usize = 512;
pub(crate) struct AwaitingLease {
    pub request: NativeRequest,
    pub deadline: router_clock::ClockInstant,
    pub capacity: Option<OwnedSemaphorePermit>,
}
struct Record {
    _capacity: OwnedSemaphorePermit,
    request: NativeRequest,
    turn: ExactTurn,
    phase: Phase,
    guard: PermissionResponseGuard,
    withdrawn: CancellationToken,
    wake: Arc<Notify>,
    reoffered: bool,
}
impl Record {
    fn session(&self) -> &str {
        self.request
            .params
            .get("threadId")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
    fn state(&self) -> RequestState {
        match self.phase {
            Phase::Open(_) => RequestState::Open,
            Phase::Decided { .. } => RequestState::Decided,
        }
    }
    fn close(self) {
        let transition =
            PendingServerRequestMachine::transition(&self.state(), RequestEvent::Close);
        debug_assert!(matches!(transition, Ok((RequestState::Closed, _))));
        self.withdrawn.cancel();
        // Dropping the guard wakes cancel drainage before any external callback.
    }
}
type Port = Arc<dyn ApprovalCustodyPort + Send + Sync>;
enum Effect {
    Admit(Box<ApprovalAsk>),
    End(WaitingRequestId, Option<MacWaitCause>),
}
#[derive(Default)]
struct Registry {
    slots: HashMap<WaitingRequestId, Record>,
    effects: VecDeque<(Port, Effect)>,
    dispatching: bool,
}
pub struct CodexApprovalHarness {
    values: Arc<HarnessApprovalValues>,
    registry: Mutex<Registry>,
    capacity: Arc<Semaphore>,
}
impl CodexApprovalHarness {
    pub fn new(values: Arc<HarnessApprovalValues>) -> Self {
        Self {
            values,
            registry: Mutex::default(),
            capacity: Arc::new(Semaphore::new(REQUEST_LIMIT)),
        }
    }
    pub fn owns_wait(&self, wait: &WaitingRequestId) -> bool {
        self.lock_registry().slots.contains_key(wait)
    }
    fn lock_registry(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    // Each caller queues under the mutation lock. One caller drains outside it, including
    // any reentrant close that was published during admission.
    fn publish(&self) {
        let mut registry = self.lock_registry();
        if registry.dispatching {
            return;
        }
        registry.dispatching = true;
        while let Some((port, event)) = registry.effects.pop_front() {
            drop(registry);
            match event {
                Effect::Admit(ask) => port.admit_ask(*ask),
                Effect::End(wait, Some(cause)) => {
                    port.wait_ended(self.values.wait_ended(wait, cause))
                }
                Effect::End(wait, None) => {
                    port.reply_handle_unavailable(self.values.reply_handle_unavailable(wait))
                }
            }
            registry = self.lock_registry();
        }
        registry.dispatching = false;
    }
    fn release(&self, wait: &WaitingRequestId) -> bool {
        // WriteFinished also revokes the one-use custody handle. A submitted
        // decision has already consumed its encoder and still owes Codex delivery.
        let mut registry = self.lock_registry();
        if registry
            .slots
            .get(wait)
            .is_some_and(|record| matches!(record.phase, Phase::Decided { .. }))
        {
            return false;
        }
        let removed = registry.slots.remove(wait);
        drop(registry);
        if let Some(record) = removed {
            record.close();
            true
        } else {
            false
        }
    }
}
impl ApprovalHarnessPort for CodexApprovalHarness {
    fn submit_started_reply(&self, submission: StartedReplySubmission) -> ReplySubmissionOutcome {
        let (wait, reply) = submission.into_parts();
        let mut registry = self.lock_registry();
        let gone = || {
            self.values
                .reply_submission_outcome(ReplySubmissionKind::SlotGoneBeforeSubmission)
        };
        let Some(record) = registry.slots.get_mut(&wait) else {
            return gone();
        };
        if PendingServerRequestMachine::transition(&record.state(), RequestEvent::Decide).is_err()
            || !record.guard.scope_is_active()
        {
            return gone();
        }
        let accepted = record.guard.commit(|disposition| {
            if disposition != ResponseCommitDisposition::Open {
                return false;
            }
            let phase = std::mem::replace(
                &mut record.phase,
                Phase::Decided {
                    result: record.request.refusal.clone(),
                    sent: false,
                },
            );
            let Phase::Open(encode) = phase else {
                return false;
            };
            if let Some(result) = encode(reply.into_kind()) {
                record.phase = Phase::Decided {
                    result,
                    sent: false,
                };
            }
            record.wake.notify_one();
            true
        });
        if !accepted {
            return gone();
        }
        self.values
            .reply_submission_outcome(ReplySubmissionKind::Handover(
                ReplyHandoverKind::HandedToConnection,
            ))
    }
    fn revoke_wait_binding(&self, revocation: WaitBindingRevocation) {
        self.release(revocation.waiting_request());
    }
    fn release_unstarted_wait(&self, release: UnstartedWaitRelease) -> WaitReleaseOutcome {
        self.values
            .wait_release_outcome(if self.release(release.waiting_request()) {
                WaitReleaseKind::ReleasedWithoutReply
            } else {
                WaitReleaseKind::AlreadyGone
            })
    }
}

pub type SessionBindingLookup = Arc<dyn Fn(&str) -> Option<LocalSessionBindingId> + Send + Sync>;
#[derive(Clone)]
pub struct CodexScope {
    pub harness: Arc<CodexApprovalHarness>,
    pub custody: Port,
    pub binding: SessionBindingLookup,
    pub owner: OwnerIncarnation,
}
pub(crate) struct Admission {
    pub turn: ExactTurn,
    pub nonce: workspace_ids::RequestId,
    pub table: NativeAnswerTable,
    pub tool: Option<ApprovalToolCallId>,
    pub guard: PermissionResponseGuard,
    pub withdrawn: CancellationToken,
    pub wake: Arc<Notify>,
}
impl CodexScope {
    pub(crate) fn reserve_request(&self) -> Option<OwnedSemaphorePermit> {
        self.harness.capacity.clone().try_acquire_owned().ok()
    }
    pub(crate) fn admit(
        &self,
        request: NativeRequest,
        ask: Admission,
        capacity: OwnedSemaphorePermit,
    ) -> Option<()> {
        if self.owner != ask.turn.run.incarnation || request.key.run != ask.turn.run {
            return None;
        }
        let scope = ApprovalScope::from_admitted_turn(
            (self.binding)(request.params.get("threadId")?.as_str()?)?,
            std::num::NonZeroU64::new(ask.turn.run.generation.number())?,
            ApprovalTurnId::parse(&ask.turn.turn.0.to_string()).ok()?,
        );
        let values = &self.harness.values;
        let message = match ask.tool {
            Some(tool) => values.admitted_tool_ask(scope, ask.nonce, ask.table.offer, tool),
            None => values.admitted_ask(scope, ask.nonce, ask.table.offer),
        };
        let wait = message.waiting_request().clone();
        let mut registry = self.harness.lock_registry();
        if registry.effects.len() >= REQUEST_LIMIT
            || registry.slots.contains_key(&wait)
            || !ask.guard.scope_is_active()
        {
            return None;
        }
        registry.slots.insert(
            wait,
            Record {
                _capacity: capacity,
                request,
                turn: ask.turn,
                phase: Phase::Open(ask.table.encode),
                guard: ask.guard,
                withdrawn: ask.withdrawn,
                wake: ask.wake,
                reoffered: true,
            },
        );
        registry
            .effects
            .push_back((self.custody.clone(), Effect::Admit(Box::new(message))));
        drop(registry);
        self.harness.publish();
        Some(())
    }
    pub(crate) fn begin_repair(&self, run: TransportRun) {
        for record in self
            .harness
            .lock_registry()
            .slots
            .values_mut()
            .filter(|s| s.turn.run == run)
        {
            record.reoffered = false;
        }
    }
    pub(crate) fn reoffer(&self, request: &NativeRequest) -> bool {
        let mut registry = self.harness.lock_registry();
        let Some(slot) = registry
            .slots
            .values_mut()
            .find(|r| r.request.key == request.key)
        else {
            return false;
        };
        if slot.request.method != request.method || slot.request.params != request.params {
            drop(registry);
            self.end(
                |s| s.request.key == request.key,
                Some(MacWaitCause::AgentConnectionLost),
            );
            return false;
        }
        if !slot.reoffered {
            slot.reoffered = true;
            if let Phase::Decided { sent, .. } = &mut slot.phase {
                *sent = false;
                slot.wake.notify_one();
            }
        }
        true
    }
    pub(crate) fn next_answer(&self, run: TransportRun, native: Option<&str>) -> Option<Value> {
        let mut registry = self.harness.lock_registry();
        for record in registry.slots.values_mut() {
            if record.turn.run != run || !record.reoffered {
                continue;
            }
            let Phase::Decided { result, sent } = &mut record.phase else {
                continue;
            };
            if *sent {
                continue;
            }
            *sent = true;
            let active = native.is_some()
                && native == record.request.params.get("turnId").and_then(Value::as_str)
                && record.guard.scope_is_active();
            return record.guard.commit(|disposition| {
                let payload = if active && disposition == ResponseCommitDisposition::Open {
                    &*result
                } else {
                    &record.request.refusal
                };
                Some(serde_json::json!({"id":record.request.key.id,"result":payload}))
            });
        }
        None
    }
    pub(crate) fn resolved(&self, key: &RequestKey) {
        self.end(
            |s| s.request.key == *key,
            Some(MacWaitCause::AgentAskWithdrawn),
        )
    }
    pub(crate) fn withdraw_unrepeated_open_requests(&self, run: TransportRun) {
        self.end(
            |s| s.turn.run == run && !s.reoffered && matches!(s.phase, Phase::Open(_)),
            Some(MacWaitCause::AgentAskWithdrawn),
        )
    }
    pub(crate) fn turn_ended(&self, run: TransportRun, id: &str) {
        self.end(
            |s| {
                s.turn.run == run
                    && s.request.params.get("turnId").and_then(Value::as_str) == Some(id)
            },
            Some(MacWaitCause::AgentAskWithdrawn),
        )
    }
    pub(crate) fn run_ended(&self, run: TransportRun, gone: bool) {
        self.end(
            |s| s.turn.run == run,
            gone.then_some(MacWaitCause::AgentConnectionLost),
        )
    }
    fn end(&self, filter: impl Fn(&Record) -> bool, cause: Option<MacWaitCause>) {
        let mut registry = self.harness.lock_registry();
        let waits = registry
            .slots
            .iter()
            .filter(|(_, s)| s.turn.run.incarnation == self.owner && filter(s))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for wait in waits {
            if let Some(slot) = registry.slots.remove(&wait) {
                slot.close();
                registry
                    .effects
                    .push_back((self.custody.clone(), Effect::End(wait, cause)));
            }
        }
        drop(registry);
        self.harness.publish();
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
                s.session() == session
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
                s.session() == session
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
                s.session() == session
                    && s.turn.run.incarnation == inc
                    && s.turn.run.generation == generation
                    && s.turn.turn == turn
            },
            Some(MacWaitCause::TurnStopRequested),
        )
    }
}
