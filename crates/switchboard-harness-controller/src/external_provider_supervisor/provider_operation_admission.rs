//! One admission per operation ID (D1 Change 4 and Change 5; state machines,
//! design note §14.1–§15.3): a reused ID must match its request, an earlier
//! send's unknown outcome blocks the session, and a new row is persisted
//! before anything reaches the agent. Decisions read the binding's cells.

use super::{
    Arc, ConversationBindingIdentity, ConversationOperationFailure,
    ConversationOperationFailureKind, ConversationOperationFailureStage,
    ExternalProviderSupervisor, LiveOperation, OperationId, PreparedOperation,
    ProviderBindingIdentity, ProviderOperationAdmission, ProviderOperationAdmissionResult,
    ProviderOperationEffect, ProviderOperationKind, ProviderOperationRecord,
    ProviderReconciliationState, SessionRef, admission_failure, failure,
    provider_admission_policy::{
        AdmissionBlockers, AdmissionClass, AdmissionMode, AdmissionRequest, EarlierOperation,
    },
    provider_operation_index::Reservation,
    snapshot_failure, snapshot_from_record, unavailable_failure,
};
use crate::{binding_dispatch_permit::BindingUncertainty, provider_operation_custody::CustodyEnd};
use router_clock::ClockInstant;
use std::{future::Future, time::Duration};
use switchboard_session_store_contracts::{SavedSessionCommand, SessionCommandRefusal};
use tokio::sync::oneshot;

#[derive(Default)]
struct ReservationContext {
    cell: Option<Arc<BindingUncertainty>>,
    can_recover_close: bool,
    unconfirmed_cancel: Option<String>,
}

/// Covers the Router's own reservation and write of an operation, never the agent's start.
const HOST_ADMISSION_BUDGET: Duration = Duration::from_secs(10);

struct AdmissionWrite {
    operation: ProviderOperationAdmission,
    target: Option<SessionRef>,
    /// The account id of the older Antigravity pool, the only one an operation row stores.
    antigravity_account_id: Option<uuid::Uuid>,
    deadline: ClockInstant,
    live: Arc<LiveOperation>,
}

fn admission_expired(
    operation: &OperationId,
    target: Option<&SessionRef>,
) -> ConversationOperationFailure {
    failure(
        ConversationOperationFailureKind::Busy,
        ConversationOperationFailureStage::Admission,
        ProviderOperationEffect::None,
        "the Router was busy and nothing was sent, so send again as a new operation",
        operation.clone(),
        target.cloned(),
    )
}

/// The refusal for an operation ID reused for a different request (R15).
const REUSED_ID_MESSAGE: &str = "request ID already used for a different request";

/// Whether a stored operation is the same request: its kind, and its target
/// when both sides know one (a create has no target yet).
pub(crate) fn same_request(
    record: &ProviderOperationRecord,
    operation_kind: ProviderOperationKind,
    known_target: Option<&SessionRef>,
) -> bool {
    record.operation_kind == operation_kind
        && match (record.target.as_ref(), known_target) {
            (Some(stored), Some(requested)) => stored == requested,
            _ => true,
        }
}

/// The refusal for a request ID already used by a different request (D1 R15).
pub(crate) fn reused_id_failure(
    operation_id: OperationId,
    target: Option<SessionRef>,
) -> ConversationOperationFailure {
    failure(
        ConversationOperationFailureKind::InvalidRequest,
        ConversationOperationFailureStage::Validation,
        ProviderOperationEffect::None,
        REUSED_ID_MESSAGE,
        operation_id,
        target,
    )
}

impl ExternalProviderSupervisor {
    /// Resolve a repeat before any account, runtime or saved-state checks.
    #[expect(
        clippy::result_large_err,
        reason = "Preserve typed controller errors on replays."
    )]
    pub(super) async fn replay_before_dispatch(
        &self,
        deadline: ClockInstant,
        operation: &OperationId,
        kind: ProviderOperationKind,
        target: &SessionRef,
    ) -> Result<Option<super::ConversationOperationSubmission>, ConversationOperationFailure> {
        let record = self
            .within_admission(deadline, operation, Some(target), async {
                self.wait_for_reservation(operation).await;
                self.stored_operation(operation, &Some(target.clone()))
                    .await
            })
            .await??;
        if let Some(record) = record {
            if !same_request(&record, kind, Some(target)) {
                return Err(reused_id_failure(operation.clone(), Some(target.clone())));
            }
            return snapshot_from_record(record)
                .map(super::existing_submission)
                .map(Some)
                .map_err(|message| snapshot_failure(operation.clone(), message));
        }
        self.require_registered_target(deadline, operation, target, kind)
            .await?;
        Ok(None)
    }

    #[expect(
        clippy::result_large_err,
        reason = "Return the typed provider failure to the existing entry."
    )]
    pub(super) async fn require_registered_target(
        &self,
        deadline: ClockInstant,
        operation: &OperationId,
        target: &SessionRef,
        kind: ProviderOperationKind,
    ) -> Result<(), ConversationOperationFailure> {
        let command = match kind {
            ProviderOperationKind::ConversationLoad => SavedSessionCommand::Load,
            ProviderOperationKind::ConversationResume => SavedSessionCommand::Resume,
            ProviderOperationKind::ConversationPrompt => SavedSessionCommand::Prompt,
            ProviderOperationKind::ConversationCancel => SavedSessionCommand::Interrupt,
            // The registrar checks the exact managed or interactive binding before teardown.
            ProviderOperationKind::ConversationClose
            | ProviderOperationKind::ConversationReopen
            | ProviderOperationKind::ConversationCreate => return Ok(()),
        };
        self.check_work_at(deadline, operation, target, command)
            .await
    }

    /// Gate a fresh command before any history attachment, restore or queue placement.
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the provider refusal sent to the caller."
    )]
    pub async fn authorize_provider_work(
        &self,
        target: &SessionRef,
        command: SavedSessionCommand,
    ) -> Result<(), ConversationOperationFailure> {
        self.check_work_at(
            self.admission_deadline(),
            &OperationId::generate(),
            target,
            command,
        )
        .await
    }

    #[expect(
        clippy::result_large_err,
        reason = "Preserve the provider refusal sent to the caller."
    )]
    async fn check_work_at(
        &self,
        deadline: ClockInstant,
        operation: &OperationId,
        target: &SessionRef,
        command: SavedSessionCommand,
    ) -> Result<(), ConversationOperationFailure> {
        let state = self
            .within_admission(deadline, operation, Some(target), async {
                self.inner
                    .store
                    .lock()
                    .await
                    .session_state_for_target(target)
                    .await
            })
            .await?
            .map_err(|_| unavailable_failure(operation.clone(), Some(target.clone())))?;
        if let Some((state, _)) = state {
            if let Err(reason) = state.authorize(command) {
                return Err(failure(
                    match reason {
                        SessionCommandRefusal::Closed => {
                            ConversationOperationFailureKind::SessionClosed
                        }
                        SessionCommandRefusal::Archived => {
                            ConversationOperationFailureKind::SessionArchived
                        }
                    },
                    ConversationOperationFailureStage::Admission,
                    ProviderOperationEffect::None,
                    &reason.to_string(),
                    operation.clone(),
                    Some(target.clone()),
                ));
            }
        } else if self.inner.authority.registration_required() {
            return Err(failure(
                ConversationOperationFailureKind::NotFound,
                ConversationOperationFailureStage::Admission,
                ProviderOperationEffect::None,
                "the session is not registered under the current enrollment",
                operation.clone(),
                Some(target.clone()),
            ));
        }
        Ok(())
    }

    pub(super) fn admission_deadline(&self) -> ClockInstant {
        self.inner
            .clock
            .monotonic_now()
            .after(HOST_ADMISSION_BUDGET)
    }

    #[expect(
        clippy::result_large_err,
        reason = "Retains the typed admission refusal."
    )]
    pub(super) async fn within_admission<T>(
        &self,
        deadline: ClockInstant,
        operation: &OperationId,
        target: Option<&SessionRef>,
        step: impl Future<Output = T>,
    ) -> Result<T, ConversationOperationFailure> {
        let clock = self.inner.clock.as_ref();
        if clock.monotonic_now() >= deadline {
            return Err(admission_expired(operation, target));
        }
        router_clock::timeout_at(clock, deadline, step)
            .await
            .map_err(|_| admission_expired(operation, target))
    }

    #[expect(
        clippy::result_large_err,
        reason = "The typed failure retains the full published operation payload."
    )]
    fn existing_operation(
        operation_id: OperationId,
        record: ProviderOperationRecord,
        operation_kind: ProviderOperationKind,
        known_target: Option<&SessionRef>,
    ) -> Result<PreparedOperation, ConversationOperationFailure> {
        if !same_request(&record, operation_kind, known_target) {
            return Err(reused_id_failure(operation_id, known_target.cloned()));
        }
        Ok(PreparedOperation::Existing(
            snapshot_from_record(record)
                .map_err(|message| snapshot_failure(operation_id, message))?,
        ))
    }

    /// Seed durable uncertainty and read owner state before the atomic reservation.
    async fn reservation_context(
        &self,
        binding: &ProviderBindingIdentity,
        request: AdmissionRequest<'_>,
    ) -> Result<ReservationContext, ()> {
        if !request.checks_blockers() {
            return Ok(ReservationContext::default());
        }
        let cell = self.inner.binding_uncertainty(binding).await?;
        let can_recover_close = request.kind.is_restore()
            || request.mode.loads_session
            || matches!(
                request.kind,
                ProviderOperationKind::ConversationClose
                    | ProviderOperationKind::ConversationReopen
            )
            || request.target.is_some_and(|target| {
                self.owner_session_activity(target)
                    != provider_session_machines::ProviderSessionActivity::NotLoaded
            });
        let unconfirmed_cancel = if request.kind == ProviderOperationKind::ConversationClose {
            request
                .target
                .and_then(|target| self.owner_session_snapshot(target))
                .and_then(|snapshot| snapshot.cancel_unconfirmed)
                .map(|input| input.operation.to_string())
        } else {
            None
        };
        Ok(ReservationContext {
            cell: Some(cell),
            can_recover_close,
            unconfirmed_cancel,
        })
    }

    fn last_ended_turn_operation(&self, request: AdmissionRequest<'_>) -> Option<uuid::Uuid> {
        if request.kind != ProviderOperationKind::ConversationPrompt
            || request.mode.class != AdmissionClass::Independent
        {
            return None;
        }
        let target = request.target?;
        let snapshots = self.session_door(target)?.existing(target)?.snapshots();
        let snapshot = snapshots.borrow();
        snapshot.live_idle_ended_turn().map(|turn| turn.operation)
    }

    #[expect(
        clippy::result_large_err,
        reason = "The admission preserves its typed refusal."
    )]
    async fn reserve_operation(
        &self,
        deadline: ClockInstant,
        binding: &ProviderBindingIdentity,
        request: AdmissionRequest<'_>,
        context: &ReservationContext,
        live: &Arc<LiveOperation>,
    ) -> Result<Reservation, ConversationOperationFailure> {
        // Only a managed Antigravity create joins this wait. Legacy reservations
        // and unknown outcomes keep their original refusal semantics.
        let managed_create = request.kind == ProviderOperationKind::ConversationCreate
            && binding.runtime.provider == collaboration_protocol::ProviderKind::Antigravity
            && request.mode.account.is_some()
            && live
                .reservation
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_none();
        let mut changes = context
            .cell
            .as_ref()
            .map(|cell| cell.subscribe_eligibility());
        let reserved = loop {
            if let Some(changes) = &mut changes {
                changes.borrow_and_update();
            }
            let last_ended_turn = self.last_ended_turn_operation(request);
            let decision = {
                // Take binding outcomes before the live index, as the store lane does.
                // All store reads finish before these guards. Reconcile may take the
                // index under the store guard and releases the store before outcomes.
                let mut outcomes = context
                    .cell
                    .as_ref()
                    .and_then(|cell| cell.outcomes.get())
                    .map(crate::binding_dispatch_permit::lock);
                let mut operations = self
                    .inner
                    .live_operations
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if self.inner.clock.monotonic_now() >= deadline {
                    return Err(admission_expired(request.operation, request.target));
                }
                let notice = request.mode.class.is_notice();
                let pending = outcomes.as_ref().and_then(|outcomes| {
                    let target = request.target?;
                    outcomes.pending_dispatches_for(target).find(|operation| {
                        (notice
                            || !operations
                                .operations
                                .get(*operation)
                                .is_some_and(|live| live.is_notice()))
                            && request.blocked_by(
                                operation,
                                EarlierOperation::InFlight {
                                    target: Some(target),
                                },
                                None,
                            )
                    })
                });
                let unknown = outcomes.as_ref().map_or_else(Vec::new, |outcomes| {
                    outcomes.scoped_blockers(
                        request.target,
                        request.mode.account,
                        context.can_recover_close,
                        matches!(
                            request.kind,
                            ProviderOperationKind::ConversationClose
                                | ProviderOperationKind::ConversationReopen
                        ),
                    )
                });
                let blocked_by_unknown = unknown.iter().any(|operation| {
                    request.blocked_by(
                        operation,
                        EarlierOperation::Unknown,
                        context.unconfirmed_cancel.as_deref(),
                    )
                });
                if let Some(pending) = pending
                    && !blocked_by_unknown
                    && !operations.operations.contains_key(request.operation)
                {
                    if notice {
                        Some(Err(AdmissionBlockers {
                            unknown: Vec::new(),
                            in_flight: vec![pending.clone()],
                        }))
                    } else {
                        None
                    }
                } else {
                    let reservation = operations.reserve(
                        binding,
                        request,
                        live,
                        unknown,
                        context.unconfirmed_cancel.as_deref(),
                    );
                    if let (Ok(Reservation::Acquired), Some(outcomes), Some(account)) =
                        (&reservation, &mut outcomes, request.mode.account)
                    {
                        outcomes.keep_create_account(request.operation.clone(), account);
                    }
                    if managed_create
                        && let Err(blockers) = &reservation
                        && blockers.unknown.is_empty()
                        && !blockers.in_flight.is_empty()
                        && blockers.in_flight.iter().all(|holder| {
                            operations.operations.get(holder).is_some_and(|held| {
                                held.kind() == Some(ProviderOperationKind::ConversationCreate)
                                    && held.account == request.mode.account
                            })
                        })
                    {
                        // Recheck both the live holder and durable uncertainty on release.
                        None
                    } else if let (Some(ended), Some(target), Err(blockers)) =
                        (last_ended_turn, request.target, &reservation)
                        && blockers.unknown.is_empty()
                        && let [holder] = blockers.in_flight.as_slice()
                        && uuid::Uuid::parse_str(holder.as_str()).ok() == Some(ended)
                        && operations
                            .operations
                            .get(holder)
                            .is_some_and(|live| live.is_turn_start_for(target))
                    {
                        // The turn has ended, but its terminal writer still holds
                        // the operation. Wait for custody release on this binding.
                        #[cfg(any(test, feature = "test-support"))]
                        if let Some(cell) = &context.cell {
                            cell.fixture.waiting(
                                target,
                                crate::binding_store_fixture::BindingFixtureWait::EndedTurnAdmission(holder.clone()),
                            );
                        }
                        None
                    } else {
                        Some(reservation)
                    }
                }
            };
            if let Some(reservation) = decision {
                break reservation;
            }
            let Some(changes) = &mut changes else {
                return Err(unavailable_failure(
                    request.operation.clone(),
                    request.target.cloned(),
                ));
            };
            self.within_admission(
                deadline,
                request.operation,
                request.target,
                changes.changed(),
            )
            .await?
            .map_err(|_| unavailable_failure(request.operation.clone(), request.target.cloned()))?;
        };
        let blocking = match reserved {
            Ok(reservation) => return Ok(reservation),
            Err(blocking) => blocking,
        };
        let blockers = [blocking.unknown.as_slice(), &blocking.in_flight].concat();
        let kinds = self
            .within_admission(
                deadline,
                request.operation,
                request.target,
                self.stored_kinds(&blockers),
            )
            .await?;
        // An operation that is only being recorded has no row yet, but it is live.
        let live_kind = |operation: &OperationId| {
            self.inner
                .live_operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .operations
                .get(operation)
                .and_then(|live| live.kind())
        };
        let kind_of = |operation: &OperationId| {
            kinds
                .get(operation)
                .copied()
                .or_else(|| live_kind(operation))
        };
        let Some(answer) = blocking.answer(kind_of) else {
            return Err(unavailable_failure(
                request.operation.clone(),
                request.target.cloned(),
            ));
        };
        Err(failure(
            blocking.failure_kind(kind_of),
            ConversationOperationFailureStage::Validation,
            ProviderOperationEffect::None,
            &answer,
            request.operation.clone(),
            request.target.cloned(),
        ))
    }

    async fn stored_kinds(
        &self,
        operations: &[OperationId],
    ) -> std::collections::BTreeMap<OperationId, ProviderOperationKind> {
        let mut kinds = std::collections::BTreeMap::new();
        if operations.is_empty() {
            return kinds;
        }
        let mut store = self.inner.store.lock().await;
        for operation in operations {
            if let Ok(Some(row)) = store.inspect(operation).await {
                kinds.insert(operation.clone(), row.operation_kind);
            }
        }
        kinds
    }

    #[expect(
        clippy::result_large_err,
        reason = "Keeps the operation identity and typed refusal."
    )]
    pub(super) async fn reserve_queued_delivery(
        &self,
        deadline: ClockInstant,
        operation_id: &OperationId,
        target: &SessionRef,
        binding: &ProviderBindingIdentity,
        mode: AdmissionMode,
    ) -> Result<Option<Arc<LiveOperation>>, ConversationOperationFailure> {
        let kind = ProviderOperationKind::ConversationPrompt;
        let existing = self
            .within_admission(deadline, operation_id, Some(target), async {
                self.wait_for_reservation(operation_id).await;
                self.stored_operation(operation_id, &Some(target.clone()))
                    .await
            })
            .await??;
        if let Some(record) = existing {
            Self::existing_operation(operation_id.clone(), record, kind, Some(target))?;
            return Ok(None);
        }
        self.require_registered_target(deadline, operation_id, target, kind)
            .await?;
        let request = AdmissionRequest {
            operation: operation_id,
            kind,
            target: Some(target),
            mode,
        };
        let context = self
            .within_admission(
                deadline,
                operation_id,
                Some(target),
                self.reservation_context(binding, request),
            )
            .await?
            .map_err(|()| unavailable_failure(operation_id.clone(), Some(target.clone())))?;
        let live = Arc::new(LiveOperation::queued_prompt(binding, target.clone(), mode));
        match self
            .reserve_operation(deadline, binding, request, &context, &live)
            .await?
        {
            Reservation::Acquired => Ok(Some(live)),
            Reservation::Occupied(prior) if prior.is_turn_start_for(target) => Ok(None),
            Reservation::Occupied(_) => Err(reused_id_failure(
                operation_id.clone(),
                Some(target.clone()),
            )),
        }
    }

    /// Owns a new reservation up to durable admission. Only the transaction
    /// finishing under the store lock can outlive the caller's deadline.
    #[expect(
        clippy::result_large_err,
        reason = "Retains the typed admission refusal."
    )]
    pub(super) async fn admit_operation(
        &self,
        deadline: ClockInstant,
        operation_id: OperationId,
        operation_kind: ProviderOperationKind,
        binding: ProviderBindingIdentity,
        known_target: Option<&SessionRef>,
        mode: AdmissionMode,
    ) -> Result<PreparedOperation, ConversationOperationFailure> {
        self.admit_scoped(
            deadline,
            operation_id,
            operation_kind,
            binding,
            known_target,
            mode,
            None,
        )
        .await
    }
    #[expect(
        clippy::too_many_arguments,
        clippy::result_large_err,
        reason = "Admission carries the selected profile's reservation into live custody"
    )]
    pub(super) async fn admit_scoped(
        &self,
        deadline: ClockInstant,
        operation_id: OperationId,
        operation_kind: ProviderOperationKind,
        binding: ProviderBindingIdentity,
        known_target: Option<&SessionRef>,
        mut mode: AdmissionMode,
        reservation: Option<Arc<dyn crate::session_authority::ReservationHandle>>,
    ) -> Result<PreparedOperation, ConversationOperationFailure> {
        let antigravity_account_id = reservation.as_ref().map(|held| held.id());
        mode.account = antigravity_account_id.or(mode.account);
        let admitted_at_ms = self.inner.now_ms();
        let failure_target = known_target.cloned();
        let lookup = async {
            self.wait_for_reservation(&operation_id).await;
            self.stored_operation(&operation_id, &failure_target).await
        };
        if let Some(record) = self
            .within_admission(deadline, &operation_id, known_target, lookup)
            .await??
        {
            return Self::existing_operation(operation_id, record, operation_kind, known_target);
        }
        if let Some(target) = known_target {
            self.require_registered_target(deadline, &operation_id, target, operation_kind)
                .await?;
        }
        let request = AdmissionRequest {
            operation: &operation_id,
            kind: operation_kind,
            target: known_target,
            mode,
        };
        let context = self
            .within_admission(
                deadline,
                &operation_id,
                known_target,
                self.reservation_context(&binding, request),
            )
            .await?
            .map_err(|()| unavailable_failure(operation_id.clone(), failure_target.clone()))?;

        #[cfg(any(test, feature = "test-support"))]
        self.pause_before_admission_reservation_for_test().await;
        let live = Arc::new(LiveOperation::reserving(
            &binding,
            known_target.cloned(),
            operation_kind,
            mode,
        ));
        *live
            .reservation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = reservation;
        if matches!(
            self.reserve_operation(deadline, &binding, request, &context, &live)
                .await?,
            Reservation::Occupied(_)
        ) {
            let lookup = async {
                self.wait_for_reservation(&operation_id).await;
                self.stored_operation(&operation_id, &failure_target).await
            };
            return match self
                .within_admission(deadline, &operation_id, known_target, lookup)
                .await??
            {
                Some(record) => {
                    Self::existing_operation(operation_id, record, operation_kind, known_target)
                }
                None => Err(unavailable_failure(operation_id, failure_target)),
            };
        }

        let write = AdmissionWrite {
            operation: ProviderOperationAdmission {
                operation_id: operation_id.clone(),
                operation_kind,
                binding: ConversationBindingIdentity::ExternalProvider { binding },
                admitted_at_ms,
            },
            target: failure_target,
            antigravity_account_id,
            deadline,
            live,
        };
        let supervisor = self.clone();
        let (reply, completion) = oneshot::channel();
        let (accept, accepted) = oneshot::channel();
        self.inner.operation_tasks.spawn(async move {
            supervisor.complete_admission(write, reply, accepted).await;
        });
        let prepared = self
            .within_admission(deadline, &operation_id, known_target, completion)
            .await?
            .map_err(|_| unavailable_failure(operation_id, known_target.cloned()))??;
        let _admission_task_ended = accept.send(());
        Ok(prepared)
    }
}
#[path = "admission_persistence.rs"]
mod admission_persistence;

#[cfg(test)]
#[path = "provider_operation_admission_test.rs"]
mod tests;
