//! Synchronous inline hand-over point implementing `ApprovalHarnessPort` for ACP responders.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use agent_client_protocol::{Responder, schema::v1::RequestPermissionResponse};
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
use crate::approval_response_barrier::PermissionResponseGuard;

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

struct LiveWaitSlot {
    connection_id: u64,
    turn_key: TurnWaitKey,
    responder: PendingAgentResponder,
    response_guard: Option<PermissionResponseGuard>,
    watcher_cancel: CancellationToken,
    is_batch: bool,
    revoked: bool,
}

#[derive(Default)]
struct HarnessState {
    slots: HashMap<WaitingRequestId, LiveWaitSlot>,
    closed_connections: HashSet<u64>,
    parked_batch_responders: HashMap<u64, Vec<PendingAgentResponder>>,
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

    /// Registers a non-cloneable responder before calling `custody.admit_ask`.
    pub(crate) fn register_wait(
        &self,
        waiting_request: WaitingRequestId,
        turn_key: TurnWaitKey,
        responder: PendingAgentResponder,
        response_guard: Option<PermissionResponseGuard>,
        is_batch: bool,
    ) -> CancellationToken {
        let watcher_cancel = CancellationToken::new();
        let connection_id = turn_key.connection_id;
        self.lock().slots.insert(
            waiting_request,
            LiveWaitSlot {
                connection_id,
                turn_key,
                responder,
                response_guard,
                watcher_cancel: watcher_cancel.clone(),
                is_batch,
                revoked: false,
            },
        );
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

    /// Lists all active waits registered for one exact turn on one connection.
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

    /// Marks a connection closed, returns all active wait IDs on it, and releases parked batch items.
    pub(crate) fn close_connection(&self, connection_id: u64) -> Vec<WaitingRequestId> {
        let (active_waits, parked, guards) = {
            let mut state = self.lock();
            state.closed_connections.insert(connection_id);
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
            let parked = state.parked_batch_responders.remove(&connection_id);
            (active_waits, parked, guards)
        };
        drop(guards);
        drop(parked);
        active_waits
    }

    /// Returns the count of currently parked unsettled batch responders (diagnostic/test helper).
    #[must_use]
    pub fn parked_batch_count(&self) -> usize {
        self.lock()
            .parked_batch_responders
            .values()
            .map(Vec::len)
            .sum()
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
                if slot.is_batch {
                    let mut state = self.lock();
                    if !state.closed_connections.contains(&slot.connection_id) {
                        state
                            .parked_batch_responders
                            .entry(slot.connection_id)
                            .or_default()
                            .push(responder);
                    }
                }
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
        let (slot, connection_closed) = {
            let mut state = self.lock();
            let Some(slot) = state.slots.remove(release.waiting_request()) else {
                return self
                    .values
                    .wait_release_outcome(WaitReleaseKind::AlreadyGone);
            };
            let closed = state.closed_connections.contains(&slot.connection_id);
            (slot, closed)
        };
        slot.watcher_cancel.cancel();
        drop(slot.response_guard);

        if slot.is_batch && !connection_closed {
            // Keep the batch member parked locally without emitting the SDK's automatic error.
            let mut state = self.lock();
            if !state.closed_connections.contains(&slot.connection_id) {
                state
                    .parked_batch_responders
                    .entry(slot.connection_id)
                    .or_default()
                    .push(slot.responder);
                return self
                    .values
                    .wait_release_outcome(WaitReleaseKind::CannotReleaseSilently);
            }
        }
        drop(slot.responder);
        self.values
            .wait_release_outcome(WaitReleaseKind::ReleasedWithoutReply)
    }
}
