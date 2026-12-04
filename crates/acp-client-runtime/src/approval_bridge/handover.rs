//! Synchronous inline hand-over point implementing `ApprovalHarnessPort` for ACP responders.

use std::{
    collections::{HashMap, HashSet},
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
use serde_json::Value;
use switchboard_approval_ports::{
    ApprovalHarnessPort, HarnessApprovalValues, ReplyHandoverKind, ReplyKind, ReplySubmissionKind,
    ReplySubmissionOutcome, StartedReplySubmission, UnstartedWaitRelease, WaitBindingRevocation,
    WaitReleaseKind, WaitReleaseOutcome, WaitingRequestId,
};
use tokio_util::sync::CancellationToken;

use super::{
    CursorQuestionReplyTable, FormReplyTable, PermissionReplyTable, ReplyTranslationFault,
    encode_cursor_question_reply, encode_form_reply, encode_permission_reply,
};
use crate::{
    approval_response_barrier::PermissionResponseGuard,
    provider_callback_claims::ProviderCallbackClaims,
};

/// Non-cloneable ACP responder paired with its per-wait lossless reply translation table.
pub enum PendingAgentResponder {
    Permission {
        responder: Responder<RequestPermissionResponse>,
        table: PermissionReplyTable,
    },
    CursorQuestion {
        responder: Responder<Value>,
        table: CursorQuestionReplyTable,
    },
    Form {
        responder: Responder<Value>,
        table: FormReplyTable,
    },
}

impl PendingAgentResponder {
    fn respond_with(
        self,
        reply: ReplyKind,
    ) -> Result<Result<(), agent_client_protocol::Error>, Box<(Self, ReplyTranslationFault)>> {
        match self {
            Self::Permission { responder, table } => match encode_permission_reply(&table, reply) {
                Ok(wire) => Ok(responder.respond(wire)),
                Err(fault) => Err(Box::new((Self::Permission { responder, table }, fault))),
            },
            Self::CursorQuestion { responder, table } => {
                match encode_cursor_question_reply(&table, reply) {
                    Ok(wire) => Ok(responder.respond(wire)),
                    Err(fault) => Err(Box::new((Self::CursorQuestion { responder, table }, fault))),
                }
            }
            Self::Form { responder, table } => match encode_form_reply(&table, reply) {
                Ok(wire) => Ok(responder.respond(wire)),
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
    fn retire_or_suppress(&self) {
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
    revoked: bool,
}

#[derive(Default)]
struct HarnessState {
    slots: HashMap<WaitingRequestId, LiveWaitSlot>,
    cancelled_turns: HashSet<TurnWaitKey>,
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

    /// Atomically checks whether `turn_key` has already been cancelled and registers the responder
    /// under the same `HarnessState` lock before calling `custody.admit_ask`.
    pub(crate) fn register_wait(
        &self,
        waiting_request: WaitingRequestId,
        turn_key: TurnWaitKey,
        responder: PendingAgentResponder,
        response_guard: Option<PermissionResponseGuard>,
        claim: WaitClaimHandle,
    ) -> Result<CancellationToken, Box<(PendingAgentResponder, Option<PermissionResponseGuard>)>>
    {
        let mut state = self.lock();
        if state.cancelled_turns.contains(&turn_key) {
            return Err(Box::new((responder, response_guard)));
        }
        let watcher_cancel = CancellationToken::new();
        let connection_id = turn_key.connection_id;
        state.slots.insert(
            waiting_request,
            LiveWaitSlot {
                connection_id,
                turn_key,
                responder,
                response_guard,
                watcher_cancel: watcher_cancel.clone(),
                claim,
                revoked: false,
            },
        );
        Ok(watcher_cancel)
    }

    /// Returns whether the wait is still unrevoked and active in this harness.
    #[must_use]
    pub(crate) fn is_wait_active(&self, waiting_request: &WaitingRequestId) -> bool {
        self.lock()
            .slots
            .get(waiting_request)
            .is_some_and(|slot| !slot.revoked)
    }

    /// Returns whether `turn_key` was marked cancelled while `waiting_request` is still active.
    #[must_use]
    pub(crate) fn is_turn_cancelled_and_wait_active(
        &self,
        turn_key: &TurnWaitKey,
        waiting_request: &WaitingRequestId,
    ) -> bool {
        let state = self.lock();
        state.cancelled_turns.contains(turn_key)
            && state
                .slots
                .get(waiting_request)
                .is_some_and(|slot| !slot.revoked)
    }

    /// Atomically marks `key` cancelled (rejecting any subsequent concurrent `register_wait`)
    /// and returns all currently active waits bound to that exact turn.
    #[must_use]
    pub(crate) fn cancel_turn_and_snapshot_waits(&self, key: TurnWaitKey) -> Vec<WaitingRequestId> {
        let mut state = self.lock();
        let waits = state
            .slots
            .iter()
            .filter(|(_, slot)| !slot.revoked && slot.turn_key == key)
            .map(|(id, _)| id.clone())
            .collect();
        state.cancelled_turns.insert(key);
        waits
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

    /// Cleans up connection-scoped cancellation state and returns all active wait IDs on it.
    pub(crate) fn close_connection(&self, connection_id: u64) -> Vec<WaitingRequestId> {
        let (active_waits, guards) = {
            let mut state = self.lock();
            state
                .cancelled_turns
                .retain(|key| key.connection_id != connection_id);
            let mut guards = Vec::new();
            let active_waits: Vec<_> = state
                .slots
                .iter_mut()
                .filter(|(_, slot)| slot.connection_id == connection_id)
                .filter_map(|(id, slot)| {
                    if let Some(guard) = slot.response_guard.take() {
                        guards.push(guard);
                    }
                    slot.watcher_cancel.cancel();
                    (!slot.revoked).then(|| id.clone())
                })
                .collect();
            (active_waits, guards)
        };
        drop(guards);
        active_waits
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

        let handover = match slot.responder.respond_with(reply.into_kind()) {
            Ok(Ok(())) => ReplyHandoverKind::HandedToConnection,
            Ok(Err(_)) => ReplyHandoverKind::NotHandedOver,
            Err(boxed) => {
                let (responder, fault) = *boxed;
                tracing::error!(?fault, "approval reply translation faulted at hand-over");
                slot.claim.retire_or_suppress();
                drop(responder);
                ReplyHandoverKind::NotHandedOver
            }
        };
        // Release the stopped-turn count immediately once hand-over completes.
        drop(response_guard);
        self.values
            .reply_submission_outcome(ReplySubmissionKind::Handover(handover))
    }

    fn revoke_wait_binding(&self, revocation: WaitBindingRevocation) {
        let guard = {
            let mut state = self.lock();
            state
                .slots
                .get_mut(revocation.waiting_request())
                .and_then(|slot| {
                    slot.revoked = true;
                    slot.watcher_cancel.cancel();
                    slot.response_guard.take()
                })
        };
        drop(guard);
    }

    fn release_unstarted_wait(&self, release: UnstartedWaitRelease) -> WaitReleaseOutcome {
        let Some(slot) = self.lock().slots.remove(release.waiting_request()) else {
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
        self.values
            .wait_release_outcome(WaitReleaseKind::ReleasedWithoutReply)
    }
}
