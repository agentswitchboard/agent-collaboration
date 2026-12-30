#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Applies schedule commands for authenticated sessions and reports for authenticated machines.

use central_engine_model::{Context, EngineTime};
use central_link_protocol::schedule_rpc::{
    ReportScheduleRunOutcome, ScheduleRunOutcome, ScheduleRunReportReply, ScheduleRunReportResult,
};
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{IdSource, workspace_decode_error::corrupt};
use fleet_schedules::{
    RunOutcome, RunReportResult, ScheduleActor, ScheduleRecipientAdmission, ScheduleService,
    StartFailureReason,
};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{MachineId, SessionRef};
use workspace_model::s4b_schedule_wire::{
    ScheduleCommandReply, ScheduleOperation, StartFailureReason as WireReason,
};

use crate::s4a_wake_composition::EngineIds;

pub async fn apply_session_schedule_command<T: CentralTransaction>(
    transaction: &mut T,
    session: SessionRef,
    operation: ScheduleOperation,
    now: EngineTime,
    ids: &dyn IdSource,
    admit_recipient: ScheduleRecipientAdmission<T>,
) -> Result<Option<ScheduleCommandReply>, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let mut ids = EngineIds(ids);
    let mut context = Context { now, ids: &mut ids };
    ScheduleService::new(transaction)
        .execute(
            &ScheduleActor::Session { session },
            &operation,
            &mut context,
            admit_recipient,
        )
        .await
}

/// Returns no reply for a machine attempting to report another machine's run.
pub async fn apply_schedule_run_report<T: CentralTransaction>(
    transaction: &mut T,
    machine: &MachineId,
    enrollment: &fleet_identity_protocol::EnrollmentId,
    report: ReportScheduleRunOutcome,
    now: EngineTime,
    ids: &dyn IdSource,
) -> Result<Option<ScheduleRunReportReply>, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let report_kind = report.outcome.kind();
    let outcome = match report.outcome {
        ScheduleRunOutcome::TurnAccepted {
            run_session_id: _,
            accepted_at,
        } => RunOutcome::Accepted { accepted_at },
        ScheduleRunOutcome::StartFailed { reason } => RunOutcome::StartFailed {
            reason: match reason {
                WireReason::MacOffline => StartFailureReason::MacOffline,
                WireReason::SessionBusy => StartFailureReason::SessionBusy,
                WireReason::InternalFault => StartFailureReason::InternalFault,
                WireReason::SessionBlocked => StartFailureReason::SessionBlocked,
                WireReason::SessionGone => StartFailureReason::SessionGone,
            },
        },
        ScheduleRunOutcome::TurnFinished {
            run_session_id: None,
            run_summary: None,
        } => RunOutcome::Finished {},
        ScheduleRunOutcome::TurnFinished {
            run_session_id,
            run_summary,
        } => RunOutcome::FinishedWithDetails {
            run_session_id,
            run_summary,
        },
        ScheduleRunOutcome::TurnFailed {
            summary,
            run_session_id: Some(run_session_id),
        } => RunOutcome::ChildFailed {
            run_session_id,
            reason: summary
                .as_str()
                .to_owned()
                .try_into()
                .map_err(|_| corrupt("run failure summary"))?,
        },
        ScheduleRunOutcome::TurnFailed {
            summary,
            run_session_id: None,
        } => RunOutcome::Failed {
            reason: summary
                .as_str()
                .to_owned()
                .try_into()
                .map_err(|_| corrupt("run failure summary"))?,
        },
    };
    let run_id = report
        .run_id
        .as_str()
        .to_owned()
        .try_into()
        .map_err(|_| corrupt("run_id"))?;
    let attempt = report
        .attempt
        .get()
        .try_into()
        .map_err(|_| corrupt("attempt"))?;
    let mut ids = EngineIds(ids);
    let mut context = Context { now, ids: &mut ids };
    let result = match ScheduleService::new(transaction)
        .report_run_outcome(
            machine,
            Some(enrollment.as_str()),
            &run_id,
            attempt,
            outcome,
            &mut context,
        )
        .await?
    {
        RunReportResult::Recorded => ScheduleRunReportResult::Recorded {},
        RunReportResult::AlreadyRecorded => ScheduleRunReportResult::AlreadyRecorded {},
        RunReportResult::StaleAttempt => ScheduleRunReportResult::StaleAttempt {},
        RunReportResult::UnknownRun => ScheduleRunReportResult::UnknownRun {},
        RunReportResult::WrongMachine => return Ok(None),
    };
    Ok(Some(ScheduleRunReportReply {
        run_id: report.run_id,
        attempt: report.attempt,
        report_kind,
        result,
    }))
}
