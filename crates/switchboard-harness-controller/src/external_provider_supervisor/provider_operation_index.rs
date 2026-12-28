//! The Router's live operations and each binding's unknown outcomes (D1
//! state machines, design note §13.4, §14.1–§15.3). An operation is in the
//! index from its reservation, before its durable insert, so a reconcile
//! never finds a durable row whose live owner wasn't reserved. Admission
//! decides on these cells, not on a store scan held under the store lock:
//! the binding's uncertainty cell says whether an earlier send's outcome is
//! unknown, and the live operations say which sends are still in flight.
//! Every lock here is short and never held across an await.

use super::{
    MAX_RETAINED_SETTLEMENTS,
    provider_admission_policy::{
        AdmissionBlockers, AdmissionClass, AdmissionMode, AdmissionRequest, DispatchMark,
        EarlierOperation,
    },
    provider_operation_finish::Retention,
};
use crate::binding_dispatch_permit::{BindingUncertainty, LiveDispatchConflict};
use crate::operation_machines::operation_record_machine::{
    AttemptEnding, DispatchAttempt, OperationRecord, OperationRecordEvent, OperationRecordMachine,
};
use crate::provider_operation_custody::{
    CancelledPromptIdentity, CustodyEnd, LaneWriteCustody, LatePromptRepairAuthority,
    OperationLifecycle,
};
use collaboration_protocol::{
    CodexGeneration, ConversationOperationFailure, ConversationOperationSettlement, EndpointRef,
    OperationId, ProviderBindingIdentity, ProviderOperationKind, SessionRef,
};
use state_machine_core::StateMachine;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError};
use tokio::sync::{Mutex, Notify};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub struct LiveOperations {
    pub operations: HashMap<OperationId, Arc<LiveOperation>>,
    terminal_order: VecDeque<OperationId>,
    /// Results whose durable write failed, in their own bounded window
    /// (design note §12.5): later settlements never evict them.
    persistence_failed_order: VecDeque<OperationId>,
}

pub enum Reservation {
    Acquired,
    Occupied(Arc<LiveOperation>),
}

/// One operation's live owner: its result once published, its binding and
/// target, and its record on the operation record machine (design note
/// §11.5, §12.5): reserving, admitted, may-have-dispatched under one
/// attempt, settling an unknown outcome, settled.
pub struct LiveOperation {
    pub(crate) account: Option<uuid::Uuid>,
    pub(crate) reservation: StdMutex<Option<Arc<dyn crate::session_authority::ReservationHandle>>>,
    pub lease: StdMutex<Option<crate::external_provider_supervisor::account_doors::DispatchLease>>,
    pub result:
        Mutex<Option<Result<ConversationOperationSettlement, ConversationOperationFailure>>>,
    pub changed: Arc<Notify>,
    /// The binding it runs on; none for an operation a test holds.
    binding: Option<(EndpointRef, CodexGeneration)>,
    kind: Option<ProviderOperationKind>,
    mark: DispatchMark,
    class: AdmissionClass,
    target: StdMutex<Option<SessionRef>>,
    lifecycle: Arc<OperationLifecycle>,
    cancel_target: Option<uuid::Uuid>,
    /// Held while a prompt waits for its session's load; taken once, by the load's end or
    /// by a cancel.
    session_load: StdMutex<Option<CancellationToken>>,
}

impl LiveOperation {
    pub(crate) fn wait_for_session_load(&self) -> CancellationToken {
        let cancelled = CancellationToken::new();
        *lock(&self.session_load) = Some(cancelled.clone());
        cancelled
    }

    pub(crate) fn waits_for_session_load(&self) -> bool {
        lock(&self.session_load).is_some()
    }

    /// `false` when a cancel came first.
    pub(crate) fn end_session_load(&self) -> bool {
        lock(&self.session_load).take().is_some()
    }

    /// `false` when the load ended first.
    pub(crate) fn cancel_session_load(&self) -> bool {
        lock(&self.session_load).take().is_some_and(|cancelled| {
            cancelled.cancel();
            true
        })
    }

    /// An operation held live with no binding, as a test does.
    #[cfg(any(test, feature = "test-support"))]
    pub fn pending() -> Self {
        Self::new(
            None,
            None,
            None,
            AdmissionMode::deferred(AdmissionClass::OwnerPlaced),
            OperationRecord::Admitted { queued: false },
        )
    }

    /// An operation reserved on `binding`, before its durable insert.
    pub fn reserving(
        binding: &ProviderBindingIdentity,
        target: Option<SessionRef>,
        kind: ProviderOperationKind,
        mode: AdmissionMode,
    ) -> Self {
        Self::new(
            Some(binding),
            target,
            Some(kind),
            mode,
            OperationRecord::Reserving,
        )
    }

    pub fn queued_prompt(
        binding: &ProviderBindingIdentity,
        target: SessionRef,
        mode: AdmissionMode,
    ) -> Self {
        Self::new(
            Some(binding),
            Some(target),
            Some(ProviderOperationKind::ConversationPrompt),
            mode,
            OperationRecord::Admitted { queued: true },
        )
    }

    pub(crate) fn is_turn_start_for(&self, target: &SessionRef) -> bool {
        self.kind == Some(ProviderOperationKind::ConversationPrompt)
            && self.target().as_ref() == Some(target)
    }

    fn new(
        binding: Option<&ProviderBindingIdentity>,
        target: Option<SessionRef>,
        kind: Option<ProviderOperationKind>,
        mode: AdmissionMode,
        record: OperationRecord,
    ) -> Self {
        let changed = Arc::new(Notify::new());
        Self {
            result: Mutex::new(None),
            reservation: StdMutex::default(),
            lease: StdMutex::default(),
            account: mode.account,
            changed: Arc::clone(&changed),
            binding: binding.map(|binding| (binding.endpoint.clone(), binding.generation.clone())),
            kind,
            mark: mode.mark,
            class: mode.class,
            target: StdMutex::new(target),
            lifecycle: Arc::new(OperationLifecycle::new(record, changed)),
            cancel_target: mode.cancel_target,
            session_load: StdMutex::default(),
        }
    }

    /// Applies one event to the operation's record. A move the record no
    /// longer allows (a stale attempt, an operation already settled) changes
    /// nothing.
    fn advance(&self, event: OperationRecordEvent) -> bool {
        let mut lifecycle = self.lifecycle.state();
        let previous = lifecycle.record;
        match OperationRecordMachine::transition(&previous, event) {
            Ok((next, _effects)) => {
                lifecycle.commit_record(previous, next);
                true
            }
            Err(_) => false,
        }
    }

    /// The operation's record now.
    pub fn record(&self) -> OperationRecord {
        self.lifecycle.state().record
    }

    pub fn holds_custody(&self) -> bool {
        self.lifecycle.state().custody.holds_custody()
    }

    pub fn finish_write(&self, reason: CustodyEnd) -> bool {
        let ended = self.lifecycle.finish_host(reason);
        if ended {
            self.release_profile();
        }
        ended
    }

    // Either the Host or the session store lane can return custody last.
    // Keeping the operation result must never keep its profile locked.
    fn release_profile(&self) {
        lock(&self.reservation).take();
        lock(&self.lease).take();
    }

    pub(crate) fn host_write_begun(&self) {
        self.lifecycle.host_write_begun();
    }

    pub fn begin_lane_write(
        self: &Arc<Self>,
        generation: &CodexGeneration,
        target: &SessionRef,
        on_end: Arc<dyn Fn() + Send + Sync>,
    ) -> Option<LaneWriteCustody> {
        if self.matches_lane_binding(generation, target) {
            let operation = Arc::clone(self);
            self.lifecycle.begin_lane_write(Arc::new(move || {
                operation.release_profile();
                on_end();
            }))
        } else {
            None
        }
    }

    pub(crate) fn authorize_late_prompt_repair(
        &self,
        generation: &CodexGeneration,
        target: &SessionRef,
        identity: &CancelledPromptIdentity,
    ) -> Option<LatePromptRepairAuthority> {
        if self.kind != Some(ProviderOperationKind::ConversationPrompt)
            || !self.matches_lane_binding(generation, target)
        {
            return None;
        }
        self.lifecycle
            .authorize_late_prompt_repair(generation.clone(), identity)
    }

    fn matches_lane_binding(&self, generation: &CodexGeneration, target: &SessionRef) -> bool {
        self.binding
            .as_ref()
            .is_some_and(|(endpoint, held_generation)| {
                endpoint == &target.endpoint && held_generation == generation
            })
            && self.target().as_ref() == Some(target)
    }

    pub(crate) async fn wait_for_result(
        &self,
    ) -> Option<Result<ConversationOperationSettlement, ConversationOperationFailure>> {
        loop {
            let changed = self.changed.notified();
            if let Some(result) = self.result.lock().await.clone() {
                return Some(result);
            }
            if matches!(self.record(), OperationRecord::Dropped) {
                return None;
            }
            changed.await;
        }
    }

    pub(crate) fn binding(&self) -> Option<&EndpointRef> {
        self.binding.as_ref().map(|(endpoint, _)| endpoint)
    }

    pub(crate) fn kind(&self) -> Option<ProviderOperationKind> {
        self.kind
    }

    pub fn is_restore(&self) -> bool {
        self.kind.is_some_and(ProviderOperationKind::is_restore)
    }

    pub(crate) fn target(&self) -> Option<SessionRef> {
        lock(&self.target).clone()
    }

    /// The durable insert answered with a row of its own: the reservation
    /// is now an admitted operation.
    pub fn admitted(&self) {
        self.advance(OperationRecordEvent::DurableInserted);
        self.changed.notify_waiters();
    }

    /// The reservation ended without a row of its own: a durable row already
    /// existed (`conflict`), or the insert failed.
    pub fn dropped(&self, conflict: bool, end: CustodyEnd) {
        self.advance(if conflict {
            OperationRecordEvent::DurableConflict
        } else {
            OperationRecordEvent::DurableInsertFailed
        });
        self.finish_write(end);
        self.changed.notify_waiters();
    }

    pub fn is_reserving(&self) -> bool {
        matches!(self.record(), OperationRecord::Reserving)
    }

    /// Its dispatch marker is being written: a new attempt may leave.
    pub fn dispatch_marked(&self) {
        self.advance(OperationRecordEvent::DispatchMarked {
            attempt: DispatchAttempt(uuid::Uuid::now_v7()),
        });
    }

    /// Its dispatch marker was undone: nothing left under that attempt.
    #[cfg(any(test, feature = "test-support"))]
    pub fn undispatched(&self) {
        if let OperationRecord::MayHaveDispatched { attempt } = self.record() {
            self.advance(OperationRecordEvent::Undispatched { attempt });
        }
    }

    /// The operation's outcome: `ending` for an attempt that may have left,
    /// not sent for one that never did. An unknown ending stays live
    /// (SettlingUnknown) until `uncertainty_recorded`.
    pub(crate) fn completed(&self, ending: AttemptEnding) {
        match self.record() {
            OperationRecord::MayHaveDispatched { attempt } => {
                self.advance(OperationRecordEvent::Completed { attempt, ending });
            }
            OperationRecord::Admitted { .. } => {
                self.advance(OperationRecordEvent::NotSent);
            }
            OperationRecord::Reserving
            | OperationRecord::Dropped
            | OperationRecord::SettlingUnknown { .. }
            | OperationRecord::Settled { .. } => {}
        }
    }

    /// Its outcome is on the binding's uncertainty cell. Its writer may
    /// still hold custody of the operation row.
    pub(crate) fn uncertainty_recorded(&self) {
        if let OperationRecord::SettlingUnknown { attempt } = self.record() {
            self.advance(OperationRecordEvent::UncertaintyRecorded { attempt });
        }
    }

    fn blocks_independent_admission(&self) -> bool {
        let lifecycle = self.lifecycle.state();
        !self.is_notice()
            && ((self.class.holds_admission() && lifecycle.custody.holds_custody())
                || self.holds_dispatch_at(&lifecycle))
    }

    pub(crate) fn is_notice(&self) -> bool {
        self.class.is_notice()
    }

    fn holds_dispatch(&self) -> bool {
        self.holds_dispatch_at(&self.lifecycle.state())
    }

    /// A mark, or a reservation on the Host's mark-before-handoff path,
    /// can block the owner line. An unmarked prompt can itself be on that line.
    fn holds_dispatch_at(
        &self,
        lifecycle: &crate::provider_operation_custody::OperationLifecycleState,
    ) -> bool {
        if let Some(marked) = lifecycle.lane_marked() {
            return lifecycle.custody.holds_custody() && marked;
        }
        let record = lifecycle.admission_record();
        lifecycle.custody.holds_custody()
            && (matches!(
                record,
                OperationRecord::Reserving | OperationRecord::Admitted { queued: false }
            ) && self.mark == DispatchMark::BeforeHandoff
                || matches!(
                    record,
                    OperationRecord::MayHaveDispatched { .. }
                        | OperationRecord::SettlingUnknown { .. }
                ))
    }
}

/// A held operation's result, for a test that locks it as a reader would.
#[cfg(any(test, feature = "test-support"))]
pub struct HeldResult(pub Arc<LiveOperation>);

#[cfg(any(test, feature = "test-support"))]
impl HeldResult {
    /// Takes the result lock now, without waiting, or `None` when it is taken.
    pub fn try_hold(&self) -> Option<impl Sized + '_> {
        self.0.result.try_lock().ok()
    }
}

impl LiveOperations {
    pub(crate) fn holds_custody_of(&self, operation: &OperationId) -> bool {
        self.operations
            .get(operation)
            .is_some_and(|live| live.holds_custody())
    }

    pub(crate) fn custodians(&self) -> impl Iterator<Item = (&OperationId, &Arc<LiveOperation>)> {
        self.operations
            .iter()
            .filter(|(_, live)| live.holds_custody())
    }

    pub fn reserve(
        &mut self,
        binding: &ProviderBindingIdentity,
        request: AdmissionRequest<'_>,
        live: &Arc<LiveOperation>,
        mut unknown: Vec<OperationId>,
        unconfirmed_cancel: Option<&str>,
    ) -> Result<Reservation, AdmissionBlockers> {
        if let Some(prior) = self.operations.get(request.operation) {
            return Ok(Reservation::Occupied(Arc::clone(prior)));
        }
        unknown.retain(|operation| {
            request.blocked_by(operation, EarlierOperation::Unknown, unconfirmed_cancel)
        });
        let in_flight = self.admission_blockers(binding, request);
        if !unknown.is_empty() || !in_flight.is_empty() {
            return Err(AdmissionBlockers { unknown, in_flight });
        }
        self.operations
            .insert(request.operation.clone(), Arc::clone(live));
        Ok(Reservation::Acquired)
    }

    pub fn begin_lane_write(
        &self,
        operation: &OperationId,
        generation: &CodexGeneration,
        target: &SessionRef,
        on_end: Arc<dyn Fn() + Send + Sync>,
    ) -> Option<LaneWriteCustody> {
        self.operations
            .get(operation)?
            .begin_lane_write(generation, target, on_end)
    }

    pub(crate) fn retain_result(&mut self, operation: OperationId, retention: Retention) {
        let order = match retention {
            Retention::Settled => &mut self.terminal_order,
            Retention::PersistenceFailed => &mut self.persistence_failed_order,
        };
        order.push_back(operation);
        Self::trim_window(order, &mut self.operations);
    }

    pub(crate) fn trim_results(&mut self) {
        Self::trim_window(&mut self.terminal_order, &mut self.operations);
        Self::trim_window(&mut self.persistence_failed_order, &mut self.operations);
    }

    fn trim_window(
        order: &mut VecDeque<OperationId>,
        operations: &mut HashMap<OperationId, Arc<LiveOperation>>,
    ) {
        if order.len() <= MAX_RETAINED_SETTLEMENTS {
            return;
        }
        // Held entries do not count against the bounded window of ended results.
        let ended = order
            .iter()
            .filter(|operation| {
                operations
                    .get(*operation)
                    .is_some_and(|live| !live.holds_custody())
            })
            .count();
        let mut excess = ended.saturating_sub(MAX_RETAINED_SETTLEMENTS);
        order.retain(|operation| {
            if excess != 0
                && operations
                    .get(operation)
                    .is_some_and(|live| !live.holds_custody())
            {
                excess -= 1;
                operations.remove(operation);
                false
            } else {
                true
            }
        });
    }

    /// Holders that overlap this admission on the target or whole binding.
    pub fn admission_blockers(
        &self,
        binding: &ProviderBindingIdentity,
        request: AdmissionRequest<'_>,
    ) -> Vec<OperationId> {
        let blocks = if request.mode.class.is_notice() {
            LiveOperation::holds_custody
        } else {
            LiveOperation::blocks_independent_admission
        };
        self.overlapping_holders(binding, request, blocks)
            .map(|(operation, _)| operation.clone())
            .collect()
    }

    pub(crate) fn lane_mark_conflict(
        &self,
        binding: &ProviderBindingIdentity,
        request: AdmissionRequest<'_>,
        ended_turn: Option<uuid::Uuid>,
    ) -> Option<LiveDispatchConflict> {
        let mut blockers = self
            .overlapping_holders(binding, request, LiveOperation::holds_dispatch)
            .filter(|(_, holder)| !request.is_own_cancel_holder(holder.kind, holder.cancel_target));
        let (operation, holder) = blockers.next()?;
        let wait_for_eligibility = ended_turn.is_some_and(|ended_turn| {
            self.operations
                .get(request.operation)
                .is_some_and(|live| !live.is_notice())
                && uuid::Uuid::parse_str(operation.as_str()).ok() == Some(ended_turn)
                && request
                    .target
                    .is_some_and(|target| holder.is_turn_start_for(target))
                && blockers.next().is_none()
        });
        Some(LiveDispatchConflict {
            operation: operation.clone(),
            wait_for_eligibility,
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn lane_mark_blocker(
        &self,
        binding: &ProviderBindingIdentity,
        request: AdmissionRequest<'_>,
    ) -> Option<OperationId> {
        self.lane_mark_conflict(binding, request, None)
            .map(|conflict| conflict.operation)
    }

    fn overlapping_holders<'a>(
        &'a self,
        binding: &'a ProviderBindingIdentity,
        request: AdmissionRequest<'a>,
        holds: fn(&LiveOperation) -> bool,
    ) -> impl Iterator<Item = (&'a OperationId, &'a Arc<LiveOperation>)> {
        self.operations.iter().filter(move |(id, operation)| {
            operation
                .binding
                .as_ref()
                .is_some_and(|(endpoint, generation)| {
                    endpoint == &binding.endpoint && generation == &binding.generation
                })
                && holds(operation)
                && provider_session_machines::operation_scope::operation_admission_conflict(
                    provider_session_machines::operation_scope::OperationScope::for_target(
                        operation.target().as_ref(),
                        operation.account,
                    ),
                    provider_session_machines::operation_scope::OperationScope::for_target(
                        request.target,
                        request.mode.account,
                    ),
                )
                && request.blocked_by(
                    id,
                    EarlierOperation::InFlight {
                        target: operation.target().as_ref(),
                    },
                    None,
                )
        })
    }
}

/// Every binding's uncertainty cell (design note §14.1).
#[derive(Default)]
pub struct UncertaintyCells {
    cells: StdMutex<HashMap<EndpointRef, Arc<BindingUncertainty>>>,
}

impl UncertaintyCells {
    pub fn slot(&self, binding: &EndpointRef) -> Arc<BindingUncertainty> {
        lock(&self.cells)
            .entry(binding.clone())
            .or_default()
            .clone()
    }
}

fn lock<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "provider_operation_index_test.rs"]
mod tests;
