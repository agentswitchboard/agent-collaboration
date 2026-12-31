//! Synchronous inline hand-over point implementing `ApprovalHarnessPort` for ACP responders.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use agent_client_protocol::{
    Responder,
    schema::v1::{RequestId, RequestPermissionResponse},
};
use provider_session_machines::{
    SessionGeneration, session_owner::OwnerIncarnation, session_turn_machine::TurnId,
};
use serde_json::{Value, json};
use switchboard_approval_ports::{
    ApprovalHarnessPort, HarnessApprovalValues, ReplyHandoverKind, ReplyKind, ReplySubmissionKind,
    ReplySubmissionOutcome, StartedReplySubmission, UnstartedWaitRelease, WaitBindingRevocation,
    WaitReleaseKind, WaitReleaseOutcome, WaitingRequestId,
};
use tokio_util::sync::CancellationToken;

use super::{
    AskingRun, ExtensionQuestionReplyTable, FormReplyOutcome, FormReplyTable, NoAnswerReason,
    PermissionReplyTable, ReplyTranslationFault, encode_extension_question_reply,
    encode_form_reply, encode_permission_reply, no_answer_reason,
    unanswered_ask::{OpenAsk, OpenAskCounts},
};
use crate::{
    UnansweredAskKind, approval_response_barrier::PermissionResponseGuard,
    provider_callback_claims::ProviderCallbackClaims,
};

/// Non-cloneable ACP responder paired with its per-wait lossless reply translation table.
pub enum PendingAgentResponder {
    Permission {
        responder: Responder<RequestPermissionResponse>,
        table: PermissionReplyTable,
    },
    ExtensionQuestion {
        responder: Responder<Value>,
        table: ExtensionQuestionReplyTable,
    },
    Form {
        responder: Responder<Value>,
        table: FormReplyTable,
    },
}

struct HandoverWrite {
    write: Result<(), agent_client_protocol::Error>,
    no_answer: Option<NoAnswerReason>,
}

impl PendingAgentResponder {
    pub(crate) const fn ask_kind(&self) -> UnansweredAskKind {
        match self {
            Self::Permission { .. } => UnansweredAskKind::Permission,
            Self::ExtensionQuestion { .. } | Self::Form { .. } => UnansweredAskKind::Question,
        }
    }

    fn respond_with(
        self,
        reply: ReplyKind,
        ask: Option<&OpenAsk>,
        no_answer: Option<NoAnswerReason>,
    ) -> Result<HandoverWrite, Box<(Self, ReplyTranslationFault)>> {
        match self {
            Self::Permission { responder, table } => match encode_permission_reply(&table, reply) {
                Ok(wire) => {
                    let error = ask
                        .zip(no_answer.as_ref())
                        .and_then(|(ask, reason)| ask.error_for(reason));
                    Ok(HandoverWrite {
                        write: responder.respond_with_result(error.map_or(Ok(wire), Err)),
                        no_answer,
                    })
                }
                Err(fault) => Err(Box::new((Self::Permission { responder, table }, fault))),
            },
            Self::ExtensionQuestion { responder, table } => {
                match encode_extension_question_reply(&table, reply) {
                    Ok(wire) => {
                        let error = ask
                            .zip(no_answer.as_ref())
                            .and_then(|(ask, reason)| ask.error_for(reason));
                        Ok(HandoverWrite {
                            write: responder.respond_with_result(error.map_or(Ok(wire), Err)),
                            no_answer,
                        })
                    }
                    Err(fault) => Err(Box::new((
                        Self::ExtensionQuestion { responder, table },
                        fault,
                    ))),
                }
            }
            Self::Form { responder, table } => match encode_form_reply(&table, reply) {
                Ok(FormReplyOutcome::Wire(wire)) => {
                    let error = ask
                        .zip(no_answer.as_ref())
                        .and_then(|(ask, reason)| ask.error_for(reason));
                    Ok(HandoverWrite {
                        write: responder.respond_with_result(error.map_or(Ok(wire), Err)),
                        no_answer,
                    })
                }
                Ok(FormReplyOutcome::BreaksRule { detail }) => {
                    let reason = NoAnswerReason::AnswerBreaksRule { detail };
                    let error = ask.and_then(|ask| ask.error_for(&reason));
                    let response = error.map_or_else(|| Ok(json!({"action": "cancel"})), Err);
                    Ok(HandoverWrite {
                        write: responder.respond_with_result(response),
                        no_answer: Some(reason),
                    })
                }
                Err(fault) => Err(Box::new((Self::Form { responder, table }, fault))),
            },
        }
    }
}

/// Exact admitted turn scope identifying a waiting request inside one ACP connection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TurnWaitKey {
    pub connection_id: u64,
    pub provider_session_id: String,
    pub incarnation: OwnerIncarnation,
    pub generation: SessionGeneration,
    pub turn: TurnId,
}

impl From<&TurnWaitKey> for AskingRun {
    fn from(key: &TurnWaitKey) -> Self {
        Self {
            provider_session_id: key.provider_session_id.clone(),
            incarnation: key.incarnation,
            generation: key.generation,
        }
    }
}

impl std::hash::Hash for TurnWaitKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.connection_id.hash(state);
        self.provider_session_id.hash(state);
        self.incarnation.0.hash(state);
        self.generation.number().hash(state);
        self.turn.0.hash(state);
    }
}

/// Callback claim reference allowing silent release of single requests and wire-filtered
/// silent release of batch members without blocking siblings in the same batch.
pub(crate) struct WaitClaimHandle {
    pub(crate) sdk_id: RequestId,
    pub(crate) claims: Arc<ProviderCallbackClaims>,
    pub(crate) is_batch: bool,
}

impl WaitClaimHandle {
    pub(crate) fn retire_or_suppress(&self) {
        if self.is_batch {
            self.claims.suppress_batch_member(&self.sdk_id);
        } else {
            self.claims.retire_silent(&self.sdk_id);
        }
    }
}

struct LiveWaitSlot {
    connection_id: u64,
    turn_key: TurnWaitKey,
    responder: PendingAgentResponder,
    response_guard: Option<PermissionResponseGuard>,
    watcher_cancel: CancellationToken,
    claim: WaitClaimHandle,
    /// What the agent still waits for; taken once it no longer does.
    open_ask: Option<OpenAsk>,
    revoked: bool,
}

#[derive(Default)]
struct HarnessState {
    slots: HashMap<WaitingRequestId, LiveWaitSlot>,
    open_asks: OpenAskCounts,
}

/// Shared ACP harness hand-over table implementing `ApprovalHarnessPort` across connections.
#[derive(Clone)]
pub struct AcpApprovalHarness {
    values: Arc<HarnessApprovalValues>,
    next_connection_id: Arc<AtomicU64>,
    state: Arc<Mutex<HarnessState>>,
}

impl AcpApprovalHarness {
    #[must_use]
    pub fn new(values: Arc<HarnessApprovalValues>) -> Self {
        Self {
            values,
            next_connection_id: Arc::new(AtomicU64::new(1)),
            state: Arc::new(Mutex::new(HarnessState::default())),
        }
    }

    #[must_use]
    pub fn allocate_connection_id(&self) -> u64 {
        self.next_connection_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Registers a live responder slot under `HarnessState` before `custody.admit_ask`.
    /// Callers must hold `admission_order` and verify `response_guard.scope_is_active()` first.
    pub(crate) fn register_wait(
        &self,
        waiting_request: WaitingRequestId,
        turn_key: TurnWaitKey,
        responder: PendingAgentResponder,
        response_guard: Option<PermissionResponseGuard>,
        claim: WaitClaimHandle,
        ask: OpenAsk,
    ) -> CancellationToken {
        let mut state = self.lock();
        let watcher_cancel = CancellationToken::new();
        let connection_id = turn_key.connection_id;
        let opened = state.open_asks.opened(&ask);
        state.slots.insert(
            waiting_request,
            LiveWaitSlot {
                connection_id,
                turn_key,
                responder,
                response_guard,
                watcher_cancel: watcher_cancel.clone(),
                claim,
                open_ask: Some(ask),
                revoked: false,
            },
        );
        drop(state);
        opened.send();
        watcher_cancel
    }

    /// Returns whether the wait is still unrevoked and active in this harness.
    #[must_use]
    pub(crate) fn is_wait_active(&self, waiting_request: &WaitingRequestId) -> bool {
        self.lock()
            .slots
            .get(waiting_request)
            .is_some_and(|slot| !slot.revoked)
    }

    /// Returns all currently active waits bound to `key` without retaining per-turn tombstones.
    #[must_use]
    pub(crate) fn waits_for_turn(&self, key: &TurnWaitKey) -> Vec<WaitingRequestId> {
        self.lock()
            .slots
            .iter()
            .filter(|(_, slot)| !slot.revoked && &slot.turn_key == key)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Lists all active waits registered for one session (and optionally one run) on one connection.
    #[must_use]
    pub(crate) fn waits_for_session(
        &self,
        connection_id: u64,
        provider_session_id: &str,
        incarnation: Option<OwnerIncarnation>,
        generation: Option<SessionGeneration>,
    ) -> Vec<WaitingRequestId> {
        self.lock()
            .slots
            .iter()
            .filter(|(_, slot)| {
                !slot.revoked
                    && slot.connection_id == connection_id
                    && slot.turn_key.provider_session_id == provider_session_id
                    && incarnation.is_none_or(|inc| slot.turn_key.incarnation == inc)
                    && generation.is_none_or(|target_gen| slot.turn_key.generation == target_gen)
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Releases response guards and returns all active wait IDs on `connection_id`.
    pub(crate) fn close_connection(&self, connection_id: u64) -> Vec<WaitingRequestId> {
        let (active_waits, guards, asks) = {
            let mut state = self.lock();
            let mut guards = Vec::new();
            let mut asks = Vec::new();
            let active_waits: Vec<_> = state
                .slots
                .iter_mut()
                .filter(|(_, slot)| slot.connection_id == connection_id)
                .filter_map(|(id, slot)| {
                    if let Some(guard) = slot.response_guard.take() {
                        guards.push(guard);
                    }
                    asks.extend(slot.open_ask.take());
                    slot.watcher_cancel.cancel();
                    (!slot.revoked).then(|| id.clone())
                })
                .collect();
            (active_waits, guards, asks)
        };
        drop(guards);
        self.close_asks(asks);
        active_waits
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn slot_count(&self) -> usize {
        self.lock().slots.len()
    }

    /// The agent no longer waits for `ask`: counts it out and tells its endpoint.
    fn close_asks(&self, asks: impl IntoIterator<Item = OpenAsk>) {
        for ask in asks {
            let closed = self.lock().open_asks.closed(&ask);
            closed.send();
        }
    }

    fn lock(&self) -> MutexGuard<'_, HarnessState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ApprovalHarnessPort for AcpApprovalHarness {
    fn submit_started_reply(&self, submission: StartedReplySubmission) -> ReplySubmissionOutcome {
        let (waiting_request, reply) = submission.into_parts();
        let slot = {
            let mut state = self.lock();
            match state.slots.get(&waiting_request) {
                Some(entry) if !entry.revoked => state.slots.remove(&waiting_request),
                _ => None,
            }
        };
        let Some(mut slot) = slot else {
            return self
                .values
                .reply_submission_outcome(ReplySubmissionKind::SlotGoneBeforeSubmission);
        };
        slot.watcher_cancel.cancel();
        let response_guard = slot.response_guard.take();

        let reply = reply.into_kind();
        let ask = slot.open_ask.take();
        let no_answer = no_answer_reason(&reply);
        let (handover, no_answer) =
            match slot.responder.respond_with(reply, ask.as_ref(), no_answer) {
                Ok(outcome) => {
                    let kind = if outcome.write.is_ok() {
                        ReplyHandoverKind::HandedToConnection
                    } else {
                        ReplyHandoverKind::NotHandedOver
                    };
                    (kind, outcome.no_answer)
                }
                Err(boxed) => {
                    let (responder, fault) = *boxed;
                    tracing::error!(?fault, "approval reply translation faulted at hand-over");
                    slot.claim.retire_or_suppress();
                    drop(responder);
                    (ReplyHandoverKind::NotHandedOver, None)
                }
            };
        // Release the stopped-turn count immediately once hand-over completes.
        drop(response_guard);
        if let (Some(ask), Some(reason), ReplyHandoverKind::HandedToConnection) =
            (&ask, no_answer, handover)
        {
            ask.answered_without(reason);
        }
        self.close_asks(ask);
        self.values
            .reply_submission_outcome(ReplySubmissionKind::Handover(handover))
    }

    fn revoke_wait_binding(&self, revocation: WaitBindingRevocation) {
        let (guard, ask) = {
            let mut state = self.lock();
            match state.slots.get_mut(revocation.waiting_request()) {
                Some(slot) => {
                    slot.revoked = true;
                    slot.watcher_cancel.cancel();
                    (slot.response_guard.take(), slot.open_ask.take())
                }
                None => (None, None),
            }
        };
        drop(guard);
        self.close_asks(ask);
    }

    fn release_unstarted_wait(&self, release: UnstartedWaitRelease) -> WaitReleaseOutcome {
        let Some(mut slot) = self.lock().slots.remove(release.waiting_request()) else {
            return self
                .values
                .wait_release_outcome(WaitReleaseKind::AlreadyGone);
        };
        slot.watcher_cancel.cancel();
        drop(slot.response_guard);
        // Clear single-request claims immediately or suppress batch-member SDK errors on the
        // outbound transport so live siblings in the same batch complete without blocking.
        slot.claim.retire_or_suppress();
        drop(slot.responder);
        self.close_asks(slot.open_ask.take());
        self.values
            .wait_release_outcome(WaitReleaseKind::ReleasedWithoutReply)
    }
}
