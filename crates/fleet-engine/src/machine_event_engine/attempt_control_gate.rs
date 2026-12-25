use super::due_batch_execution::{DueDiscoveryError, SourceDiscovery, WholeUnitOutcome};
use super::engine_host_binding::{EngineHost, FleetEngine};
use super::machine_store_adapter::classify_corrupt_subject_row;
use super::{
    attempt_statements::plan_observed_attempt_delete,
    attempt_store::read_guarded_attempt,
    transition_batch_writes::{BatchApplyFailure, classify_batch_application},
};
use central_engine_model::{AttemptState, RetirementThreshold};
use central_storage::{AlarmPublicationFailure, StoreFailure};
use fleet_contracts::{
    AlarmResult, ControlGate, EngineSubject, FailureOutcome, LegacyUnitOutcome, ObservedControl,
};
use fleet_runtime_ports::CentralStore as _;

impl<Host: EngineHost> FleetEngine<'_, Host> {
    /// A look-ahead read must never turn a future retry into a runnable unit.
    /// A damaged record is left for its normal charging path in the pass.
    pub async fn eligible_for_look_ahead(
        &self,
        subject: &EngineSubject,
        now: central_engine_model::EngineTime,
    ) -> Result<bool, StoreFailure> {
        let Some(stored) = read_guarded_attempt(self.central_store(), subject).await? else {
            return Ok(true);
        };
        Ok(match stored.decoded_failure_record {
            Ok(record) => match record.state {
                AttemptState::Retired { .. } => false,
                AttemptState::Failing { next_try_at } => next_try_at <= now,
            },
            Err(_) => true,
        })
    }

    /// Runs one unit under its own attempt record: the record gates the run, a
    /// success clears only the record the gate observed, and a failure charges
    /// this subject alone, so one failing subject never holds another.
    /// Returns the work done and whether Central's store failed.
    pub async fn run_attempt_controlled_unit(
        &self,
        subject: &EngineSubject,
        threshold: RetirementThreshold,
        run: impl AsyncFnOnce(&ObservedControl) -> Result<WholeUnitOutcome, LegacyUnitOutcome>,
    ) -> (AlarmResult, bool) {
        let empty = AlarmResult::default();
        let observed = match self.check_attempt_control_gate(subject, threshold).await {
            ControlGate::Run(observed) => observed,
            ControlGate::Skip | ControlGate::Uncertain => return (empty, false),
            ControlGate::CentralDown(failure) => {
                self.observe_engine_store_down(subject, failure);
                return (empty, true);
            }
        };
        match run(&observed).await {
            Ok(WholeUnitOutcome::Skipped) => (empty, false),
            Ok(WholeUnitOutcome::Completed(work)) => {
                #[cfg(feature = "test-support")]
                self.engine_test_pause_points()
                    .reached_engine(
                        fleet_runtime::PausePoint::BeforeControlClear,
                        subject.kind.0,
                    )
                    .await;
                match self
                    .clear_observed_attempt_control(subject, &observed)
                    .await
                {
                    Err(BatchApplyFailure::StorageFailed(_) | BatchApplyFailure::Rejected(_)) => {
                        (empty, true)
                    }
                    Ok(())
                    | Err(BatchApplyFailure::Superseded | BatchApplyFailure::StorageAnswerLost) => {
                        (work, false)
                    }
                }
            }
            Err(LegacyUnitOutcome::CentralDown(failure)) => {
                self.observe_engine_store_down(subject, failure);
                (empty, true)
            }
            Err(outcome) => match outcome.failure_class() {
                Some(class) => (
                    empty,
                    matches!(
                        self.record_control_attempt_failure_for_workspaces(
                            subject,
                            class,
                            threshold,
                            outcome.affected_workspaces(),
                        )
                        .await,
                        FailureOutcome::StoreDown(_)
                    ),
                ),
                None => (empty, false),
            },
        }
    }

    /// Poll discovery only after the source gate admits it. A successful read
    /// clears only the failure observed at that gate.
    pub async fn run_source_controlled_discovery<T, F>(
        &self,
        subject: &EngineSubject,
        discover: F,
    ) -> SourceDiscovery<T>
    where
        F: Future<Output = Result<T, DueDiscoveryError>>,
    {
        let observed = match self
            .check_attempt_control_gate(subject, RetirementThreshold::DEFAULT)
            .await
        {
            ControlGate::Run(observed) => observed,
            ControlGate::Skip | ControlGate::Uncertain => return SourceDiscovery::Skipped,
            ControlGate::CentralDown(failure) => {
                self.observe_engine_store_down(subject, failure.clone());
                return SourceDiscovery::StoreDown(failure);
            }
        };
        match discover.await {
            Ok(value) => match self
                .clear_observed_attempt_control(subject, &observed)
                .await
            {
                Ok(())
                | Err(BatchApplyFailure::Superseded | BatchApplyFailure::StorageAnswerLost) => {
                    SourceDiscovery::Discovered(value)
                }
                Err(BatchApplyFailure::StorageFailed(failure)) => {
                    SourceDiscovery::StoreDown(failure)
                }
                Err(BatchApplyFailure::Rejected(_)) => {
                    SourceDiscovery::StoreDown(StoreFailure::Unavailable)
                }
            },
            Err(DueDiscoveryError::InvalidBounds(_)) => {
                SourceDiscovery::StoreDown(StoreFailure::AlarmUnpublishable {
                    reason: AlarmPublicationFailure::NowOutOfRange,
                })
            }
            Err(DueDiscoveryError::ReadFailed(StoreFailure::AnswerLost)) => {
                SourceDiscovery::Skipped
            }
            Err(DueDiscoveryError::ReadFailed(StoreFailure::Corrupt { reason })) => {
                match self
                    .record_control_attempt_failure_for_workspaces(
                        subject,
                        classify_corrupt_subject_row(reason),
                        RetirementThreshold::DEFAULT,
                        &[],
                    )
                    .await
                {
                    FailureOutcome::StoreDown(failure) => SourceDiscovery::StoreDown(failure),
                    FailureOutcome::Recorded(_)
                    | FailureOutcome::Superseded
                    | FailureOutcome::Uncertain => SourceDiscovery::Skipped,
                }
            }
            Err(DueDiscoveryError::ReadFailed(
                failure @ (StoreFailure::Unavailable | StoreFailure::AlarmUnpublishable { .. }),
            )) => {
                self.observe_engine_store_down(subject, failure.clone());
                SourceDiscovery::StoreDown(failure)
            }
        }
    }

    pub async fn check_attempt_control_gate(
        &self,
        subject: &EngineSubject,
        threshold: RetirementThreshold,
    ) -> ControlGate {
        let stored = match read_guarded_attempt(self.central_store(), subject).await {
            Ok(None) => return ControlGate::Run(ObservedControl::Absent),
            Ok(Some(stored)) => stored,
            Err(StoreFailure::AnswerLost) => return ControlGate::Uncertain,
            Err(failure) => return ControlGate::CentralDown(failure),
        };
        match &stored.decoded_failure_record {
            Ok(record) => match record.state {
                AttemptState::Retired { .. } => ControlGate::Skip,
                AttemptState::Failing { next_try_at } => match self.current_engine_time() {
                    Ok(now) if next_try_at <= now => ControlGate::Run(ObservedControl::Present(
                        stored.observed_attempt_guard.clone(),
                    )),
                    Ok(_) => ControlGate::Skip,
                    Err(failure) => ControlGate::CentralDown(failure),
                },
            },
            Err(corruption) => match self
                .write_observed_control_attempt_failure(
                    subject,
                    corruption.to_corrupt_row_failure(),
                    threshold,
                    &stored,
                )
                .await
            {
                FailureOutcome::Recorded(_) | FailureOutcome::Superseded => ControlGate::Skip,
                FailureOutcome::Uncertain => ControlGate::Uncertain,
                FailureOutcome::StoreDown(failure) => ControlGate::CentralDown(failure),
            },
        }
    }

    /// Clears the record this run observed at its gate, and nothing when it
    /// observed none: a newer failure written meanwhile survives (C3).
    pub(crate) async fn clear_observed_attempt_control(
        &self,
        subject: &EngineSubject,
        observed: &ObservedControl,
    ) -> Result<(), BatchApplyFailure> {
        let guard = match observed {
            ObservedControl::Absent => return Ok(()),
            ObservedControl::Present(guard) => guard,
        };
        let mut statements =
            crate::DueWritePlan::from(vec![plan_observed_attempt_delete(subject, guard)]);
        if let Some(change) = crate::due_change_for_attempt(subject) {
            let now = self
                .current_engine_time()
                .map_err(BatchApplyFailure::StorageFailed)?;
            statements.append(
                crate::plan_due_table_change(&change, now)
                    .map_err(BatchApplyFailure::StorageFailed)?,
            );
        }
        classify_batch_application(
            self.central_store()
                .run_batch(statements.finish(self.running_pass()))
                .await,
        )
    }
}
