#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! S4b due transactions and the post-commit schedule-start port.

use central_engine_model::{
    Context, EngineTime, FailureRecord, InstanceKey, ItemFailureClass, MachineKind,
};
use central_link_protocol::schedule_rpc::{StartScheduleRun, StartScheduleRunAdmission};
use central_storage::{CorruptReason, StoreFailure};
use fleet_contracts::EngineSubject;
use fleet_engine::{
    CheckedAttempt, CheckedDueFailure, CheckedDueUnit, DueItemKey, DueKind, due_item_occurrence,
    observe_checked_attempt, record_checked_attempt,
};
use fleet_identity_protocol::OrganizationId;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{Clock, IdSource, workspace_decode_error::corrupt};
use fleet_schedules::{
    DispatchedRunAttachment, RunStart, ScheduleDueResult, ScheduleRunId, ScheduleService,
    StartAttempt, StartDispatchFailure,
};
use futures_util::future::BoxFuture;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::sync::Arc;
use workspace_ids::{AutomationId, CentralSessionId, MachineId};

use crate::s4a_wake_composition::{EngineIds, transaction_now};

pub trait S4bScheduleTransactions: Send + Sync {
    fn reconnect(&self, work: ReconnectSchedules) -> BoxFuture<'_, Result<(), StoreFailure>>;
    fn apply_due(
        &self,
        work: S4bDueWork,
    ) -> BoxFuture<'_, Result<S4bDueApplied, CheckedDueFailure>>;
    fn charge_rejected_due(
        &self,
        rejected: Box<RejectedS4bDue>,
    ) -> BoxFuture<'_, Result<Option<FailureRecord>, CheckedDueFailure>>;
    fn is_machine_connected_for_schedules(&self, machine: &MachineId) -> bool;
    fn dispatch_run_start(
        &self,
        organization: OrganizationId,
        start: StartScheduleRun,
    ) -> BoxFuture<'_, Result<StartScheduleRunAdmission, fleet_rpc::ScheduleCallFailure>>;
    fn record_start_dispatch_failed(
        &self,
        work: FailedScheduleStart,
    ) -> BoxFuture<'_, Result<(), StoreFailure>>;
    fn schedule_start_is_owed(
        &self,
        check: ScheduleStartWriteCheck,
    ) -> BoxFuture<'_, Result<bool, StoreFailure>>;
    #[cfg(feature = "test-support")]
    fn execute_command(
        &self,
        command: S4bScheduleCommand,
    ) -> BoxFuture<'_, Result<workspace_model::s4b_schedule_wire::ScheduleCommandReply, StoreFailure>>
    {
        drop(command);
        Box::pin(async { Err(StoreFailure::Unavailable) })
    }
}

pub struct ScheduleStartWriteCheck {
    pub(crate) run_id: ScheduleRunId,
    pub(crate) attempt: StartAttempt,
    pub(crate) machine_id: MachineId,
    pub(crate) enrollment_id: fleet_identity_protocol::EnrollmentId,
    pub(crate) session_id: workspace_ids::SessionId,
}

impl ScheduleStartWriteCheck {
    pub async fn check<T: CentralTransaction + Send>(self, tx: &mut T) -> Result<bool, StoreFailure>
    where
        <T::Database as Database>::Arguments: IntoArguments<T::Database>,
        String:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<String>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<i64>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
    {
        ScheduleService::new(tx)
            .schedule_start_is_owed(
                &self.run_id,
                self.attempt,
                &self.machine_id,
                self.enrollment_id.as_str(),
                &self.session_id,
            )
            .await
    }
}

pub struct FailedScheduleStart {
    pub(crate) run_id: ScheduleRunId,
    pub(crate) attempt: StartAttempt,
    pub(crate) failure: StartDispatchFailure,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) ids: Arc<dyn IdSource>,
}

impl FailedScheduleStart {
    pub async fn apply<T: CentralTransaction + Send>(self, tx: &mut T) -> Result<(), StoreFailure>
    where
        <T::Database as Database>::Arguments: IntoArguments<T::Database>,
        String:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<String>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<i64>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
    {
        let now = transaction_now(self.clock.as_ref())?;
        let mut ids = EngineIds(self.ids.as_ref());
        let mut context = Context { now, ids: &mut ids };
        ScheduleService::new(tx)
            .record_start_dispatch_failed(&self.run_id, self.attempt, self.failure, &mut context)
            .await
    }
}

pub(crate) fn wire_start(start: &RunStart) -> Result<StartScheduleRun, StoreFailure> {
    Ok(StartScheduleRun {
        fresh_launch: None,
        run_id: start
            .run_id
            .as_str()
            .to_owned()
            .try_into()
            .map_err(|_| corrupt("run_id"))?,
        schedule_id: start.schedule_id.clone(),
        attempt: start
            .attempt
            .get()
            .try_into()
            .map_err(|_| corrupt("attempt"))?,
        due_at: start.due_at,
        machine_id: start.target.machine_id.clone(),
        session_id: start.target.session_id.clone(),
        frozen_instruction: start.instruction_text.clone(),
        run_timeout_seconds: start
            .timeout
            .seconds()
            .try_into()
            .map_err(|_| corrupt("run_timeout_seconds"))?,
        open_if_unloaded: Default::default(),
        reply_budget_ms: None,
    })
}

#[cfg(feature = "test-support")]
pub struct S4bScheduleCommand {
    pub command: workspace_model::s4b_schedule_wire::ScheduleCommand,
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn IdSource>,
}

#[cfg(feature = "test-support")]
impl S4bScheduleCommand {
    pub async fn apply<T: CentralTransaction + Send>(
        self,
        tx: &mut T,
    ) -> Result<
        fleet_mail::direct_store_writes::DirectWriteOutcome<
            workspace_model::s4b_schedule_wire::ScheduleCommandReply,
        >,
        fleet_mail::direct_store_writes::DirectApplyFailure,
    >
    where
        <T::Database as Database>::Arguments: IntoArguments<T::Database>,
        String:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<String>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<i64>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
    {
        let now = transaction_now(self.clock.as_ref())?;
        let mut ids = EngineIds(self.ids.as_ref());
        let mut context = Context { now, ids: &mut ids };
        let write = self.command.operation.operation_id().is_some();
        let answer = ScheduleService::new(tx)
            .execute(
                &fleet_schedules::ScheduleActor::from(&self.command.caller),
                &self.command.operation,
                &mut context,
                |transaction, target| {
                    Box::pin(async move {
                        use sqlx_core::row::Row;
                        let row = sqlx_core::query::query::<T::Database>(
                            "SELECT s.central_session_id
                             FROM actor_machine_sessions AS s
                             JOIN login_machine_approvals AS e ON e.approval_id = s.current_enrollment_id
                             WHERE s.current_machine_id = ?1 AND s.current_agent_session_id = ?2
                               AND s.session_state = 'active'
                               AND e.state = 'enrolled' AND e.ended_at IS NULL",
                        )
                        .bind(target.machine_id.as_str().to_owned())
                        .bind(target.session_id.as_str().to_owned())
                        .fetch_optional(transaction.executor())
                        .await
                        .map_err(|_| StoreFailure::Unavailable)?;
                        let central_session_id = row
                            .map(|row| {
                                let id: String = row
                                    .try_get("central_session_id")
                                    .map_err(|_| corrupt("actor_machine_sessions.central_session_id"))?;
                                id.parse::<workspace_ids::CentralSessionId>()
                                    .map_err(|_| corrupt("actor_machine_sessions.central_session_id"))
                            })
                            .transpose()?;
                        Ok(fleet_schedules::AdmittedScheduleRecipient::Admitted {
                            central_session_id,
                        })
                    })
                },
            )
            .await?
            .ok_or_else(|| corrupt("s4b schedule fixture recipient"))?;
        Ok(fleet_mail::direct_store_writes::DirectWriteOutcome {
            outcome: answer,
            alarm: write.then_some(central_storage::EngineAlarmPlan::Recompute),
        })
    }
}

/// Which S4b due row is applied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum S4bDueKind {
    Schedule,
    Run,
}

impl S4bDueKind {
    pub(crate) fn machine_kind(self) -> MachineKind {
        match self {
            Self::Schedule => MachineKind("s4b_schedule"),
            Self::Run => MachineKind("s4b_schedule_run"),
        }
    }

    fn due_kind(self) -> DueKind {
        match self {
            Self::Schedule => DueKind::S4bSchedule,
            Self::Run => DueKind::S4bScheduleRun,
        }
    }
}

/// The attempt record an S4b schedule's due row runs under, its unreadable row included.
pub(crate) fn s4b_schedule_subject(key: InstanceKey) -> EngineSubject {
    EngineSubject {
        kind: S4bDueKind::Schedule.machine_kind(),
        key,
    }
}

/// The attempt record an S4b run's due row runs under, its unreadable row included.
pub(crate) fn s4b_run_subject(key: InstanceKey) -> EngineSubject {
    EngineSubject {
        kind: S4bDueKind::Run.machine_kind(),
        key,
    }
}

/// One due S4b row, with Central's injected clock and ids it is applied with. The time is
/// read from the clock only inside the lent transaction, never when the row is dispatched.
pub struct S4bDueWork {
    pub(crate) kind: S4bDueKind,
    pub(crate) key: InstanceKey,
    pub(crate) occurrence: EngineTime,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) ids: Arc<dyn IdSource>,
}

/// One applied S4b due unit, and the run recorded at its occurrence.
pub struct S4bDueApplied {
    pub(crate) launch: Option<PendingScheduleLaunch>,
    pub unit: CheckedDueUnit<Box<RejectedS4bDue>>,
    pub recorded_run: bool,
    pub start: Option<RunStart>,
    pub dispatched_attachment: Option<DispatchedRunAttachment>,
    pub missing_live_attachment: Option<CentralSessionId>,
}

/// A due unit rolled back, charged afterwards to its own subject while its due row still
/// stands for the same occurrence.
pub struct RejectedS4bDue {
    work: S4bDueWork,
    attempt: Option<FailureRecord>,
    class: ItemFailureClass,
}

/// The owning host must roll back before returning this result to the Engine.
pub enum S4bDueRollback {
    Rejected(Box<RejectedS4bDue>),
    Failed(CheckedDueFailure),
}

impl S4bDueRollback {
    pub fn after_rollback(self) -> Result<S4bDueApplied, CheckedDueFailure> {
        match self {
            Self::Rejected(rejected) => Ok(S4bDueApplied {
                launch: None,
                unit: CheckedDueUnit::Rejected(rejected),
                recorded_run: false,
                start: None,
                dispatched_attachment: None,
                missing_live_attachment: None,
            }),
            Self::Failed(failure) => Err(failure),
        }
    }
}

fn corrupt_class(reason: CorruptReason) -> ItemFailureClass {
    let column = match reason {
        CorruptReason::BadValue { column }
        | CorruptReason::UnknownKind { column }
        | CorruptReason::MissingColumn { column } => column,
    };
    ItemFailureClass::CorruptRow {
        column,
        raw_value: None,
    }
}

fn applied(
    unit: CheckedDueUnit<Box<RejectedS4bDue>>,
    recorded_run: bool,
    start: Option<RunStart>,
    dispatched_attachment: Option<DispatchedRunAttachment>,
    missing_live_attachment: Option<CentralSessionId>,
) -> S4bDueApplied {
    S4bDueApplied {
        launch: None,
        unit,
        recorded_run,
        start,
        dispatched_attachment,
        missing_live_attachment,
    }
}

impl S4bDueWork {
    fn subject(&self) -> EngineSubject {
        EngineSubject {
            kind: self.kind.machine_kind(),
            key: self.key.clone(),
        }
    }

    fn rejected(self, attempt: Option<FailureRecord>, class: ItemFailureClass) -> S4bDueRollback {
        S4bDueRollback::Rejected(Box::new(RejectedS4bDue {
            work: self,
            attempt,
            class,
        }))
    }

    /// Applies the row under its own attempt record on the lent transaction.
    pub async fn apply<T: CentralTransaction + Send>(
        self,
        transaction: &mut T,
        machine_connected: &(dyn Fn(&MachineId) -> bool + Sync),
        grants: &dyn ScheduleGrantIssuer,
    ) -> Result<S4bDueApplied, S4bDueRollback>
    where
        <T::Database as Database>::Arguments: IntoArguments<T::Database>,
        String:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<String>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<i64>: Type<T::Database>
            + for<'query> Encode<'query, T::Database>
            + for<'row> Decode<'row, T::Database>,
        for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
    {
        let failed =
            |failure: StoreFailure| S4bDueRollback::Failed(CheckedDueFailure::from_store(failure));
        // Read after the host's write lock was taken: a unit that waited acts on now.
        let now = transaction_now(self.clock.as_ref()).map_err(failed)?;
        let subject = self.subject();
        let previous = match observe_checked_attempt(transaction, &subject, now)
            .await
            .map_err(failed)?
        {
            CheckedAttempt::Deferred => {
                return Ok(applied(CheckedDueUnit::Stale, false, None, None, None));
            }
            CheckedAttempt::Ready(previous) => previous,
            CheckedAttempt::Corrupt(class) => {
                return record_checked_attempt(
                    transaction,
                    &subject,
                    None,
                    class,
                    now,
                    self.ids.as_ref(),
                )
                .await
                .map(|saved| {
                    applied(
                        saved.map_or(CheckedDueUnit::Stale, CheckedDueUnit::Failed),
                        false,
                        None,
                        None,
                        None,
                    )
                })
                .map_err(failed);
            }
        };
        let mut ids = EngineIds(self.ids.as_ref());
        let mut context = Context { now, ids: &mut ids };
        let mut service = ScheduleService::new(transaction);
        let subject_key = || {
            fleet_runtime_ports::workspace_decode_error::corrupt("engine_due_entries.subject_key")
        };
        let result = match self.kind {
            S4bDueKind::Schedule => match AutomationId::try_from(self.key.0.clone()) {
                Ok(id) => {
                    service
                        .fire_schedule(&id, self.occurrence, machine_connected, &mut context)
                        .await
                }
                Err(_) => Err(subject_key()),
            },
            S4bDueKind::Run => match ScheduleRunId::try_from(self.key.0.clone()) {
                Ok(id) => {
                    service
                        .progress_run(&id, self.occurrence, machine_connected, &mut context)
                        .await
                }
                Err(_) => Err(subject_key()),
            },
        };
        match result {
            Ok(ScheduleDueResult::Stale) => {
                Ok(applied(CheckedDueUnit::Stale, false, None, None, None))
            }
            Ok(ScheduleDueResult::Applied {
                recorded_run,
                start,
                dispatched_attachment,
                missing_live_attachment,
            }) => {
                let launch = if let Some(start) = &start
                    && let Some(facts) = service
                        .prepare_fresh_launch(start, dispatched_attachment.as_deref(), &mut context)
                        .await
                        .map_err(failed)?
                {
                    if fleet_machine_login::read_active_allowance_generation(
                        transaction,
                        &start.target.machine_id,
                        &facts.workspace,
                    )
                    .await
                    .map_err(failed)?
                    .is_none()
                    {
                        return Err(failed(StoreFailure::Unavailable));
                    }
                    Some(grants.issue(facts, now).map_err(failed)?)
                } else {
                    None
                };
                let mut outcome = applied(
                    CheckedDueUnit::Applied {
                        ready: None,
                        retired_recipient: None,
                    },
                    recorded_run,
                    start,
                    dispatched_attachment.map(|attachment| *attachment),
                    missing_live_attachment,
                );
                outcome.launch = launch;
                Ok(outcome)
            }
            // A damaged schedule or run fails only its own subject, after the rollback.
            Err(StoreFailure::Corrupt { reason }) => {
                Err(self.rejected(previous, corrupt_class(reason)))
            }
            Err(failure) => Err(failed(failure)),
        }
    }
}

impl RejectedS4bDue {
    /// Records the rejection against its subject, unless the subject's attempt or its due row
    /// moved meanwhile: a row repaired, rescheduled or removed after the rollback is new work,
    /// and the old occurrence's failure is never charged to it. The charge is timed by the
    /// clock read inside this transaction.
    pub async fn charge<T: CentralTransaction>(
        self,
        transaction: &mut T,
    ) -> Result<Option<FailureRecord>, CheckedDueFailure>
    where
        <T::Database as Database>::Arguments: IntoArguments<T::Database>,
        String:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<String>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<i64>: Type<T::Database>
            + for<'query> Encode<'query, T::Database>
            + for<'row> Decode<'row, T::Database>,
        for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
    {
        let now =
            transaction_now(self.work.clock.as_ref()).map_err(CheckedDueFailure::from_store)?;
        let key = DueItemKey {
            kind: self.work.kind.due_kind(),
            subject: self.work.key.clone(),
        };
        let standing = due_item_occurrence(transaction, &key)
            .await
            .map_err(CheckedDueFailure::from_store)?;
        if standing != Some(self.work.occurrence.timestamp_millis()) {
            return Ok(None);
        }
        let subject = self.work.subject();
        let observed = observe_checked_attempt(transaction, &subject, now)
            .await
            .map_err(CheckedDueFailure::from_store)?;
        let CheckedAttempt::Ready(previous) = observed else {
            return Ok(None);
        };
        if previous != self.attempt {
            return Ok(None);
        }
        record_checked_attempt(
            transaction,
            &subject,
            previous.as_ref(),
            self.class,
            now,
            self.work.ids.as_ref(),
        )
        .await
        .map_err(CheckedDueFailure::from_store)
    }
}

pub struct ReconnectSchedules {
    pub(crate) machine: MachineId,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) ids: Arc<dyn IdSource>,
}
impl ReconnectSchedules {
    pub async fn apply<T: CentralTransaction + Send>(
        self,
        tx: &mut T,
    ) -> Result<
        fleet_mail::direct_store_writes::DirectWriteOutcome<()>,
        fleet_mail::direct_store_writes::DirectApplyFailure,
    >
    where
        <T::Database as Database>::Arguments: IntoArguments<T::Database>,
        String:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<String>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<i64>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
    {
        let now = transaction_now(self.clock.as_ref())?;
        let mut ids = EngineIds(self.ids.as_ref());
        let mut context = Context { now, ids: &mut ids };

        let dirty = ScheduleService::new(tx)
            .trigger_reconnect_catch_up(&self.machine, &mut context)
            .await?;
        Ok(fleet_mail::direct_store_writes::DirectWriteOutcome {
            outcome: (),
            alarm: dirty.then_some(central_storage::EngineAlarmPlan::Recompute),
        })
    }
}

#[path = "schedules/s4b_schedule_grant.rs"]
mod grant;
pub use grant::{PendingScheduleLaunch, ScheduleGrantIssuer};
