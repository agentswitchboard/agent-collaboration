#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Applies only reports made by a run's machine and remembers exact accepted reports.

use central_engine_model::{Context, EngineTime, Machine};
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use serde::{Deserialize, Serialize};
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type};
use workspace_ids::{ChangeId, MachineId};

use crate::s4b_schedule_execution::checked;
use crate::s4b_schedule_model::mint;
use crate::s4b_schedule_repository::ScheduleRepository;
use crate::s4b_schedule_store_rows::{decode_json, json};
use crate::{
    RunFailureSummary, ScheduleRunEvent, ScheduleRunId, ScheduleRunMachine, StartAttempt,
    StartFailureReason,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RunOutcome {
    Accepted { accepted_at: EngineTime },
    StartFailed { reason: StartFailureReason },
    Finished {},
    Failed { reason: RunFailureSummary },
}

impl RunOutcome {
    fn key(&self, attempt: StartAttempt) -> String {
        let kind = match self {
            Self::Accepted { .. } => "accepted",
            Self::StartFailed { .. } => "start_failed",
            Self::Finished {} => "finished",
            Self::Failed { .. } => "failed",
        };
        format!("{kind}_{}", attempt.get())
    }

    fn event(&self, attempt: StartAttempt) -> ScheduleRunEvent {
        match self {
            Self::Accepted { accepted_at } => ScheduleRunEvent::TurnAccepted {
                attempt,
                accepted_at: *accepted_at,
            },
            Self::StartFailed { reason } => ScheduleRunEvent::StartRejected {
                attempt,
                reason: *reason,
            },
            Self::Finished {} => ScheduleRunEvent::TurnFinished,
            Self::Failed { reason } => ScheduleRunEvent::TurnFailed {
                reason: reason.clone(),
            },
        }
    }
}

pub enum RunReportResult {
    Recorded,
    AlreadyRecorded,
    StaleAttempt,
    UnknownRun,
    WrongMachine,
}

pub(crate) async fn report_run_outcome<T: CentralTransaction>(
    repository: &mut ScheduleRepository<'_, T>,
    machine: &MachineId,
    enrollment: Option<&str>,
    run_id: &ScheduleRunId,
    attempt: StartAttempt,
    outcome: RunOutcome,
    context: &mut Context<'_>,
) -> Result<RunReportResult, StoreFailure>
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
    let Some(entry) = repository.run_entry(run_id.as_str()).await? else {
        return Ok(RunReportResult::UnknownRun);
    };
    let run = entry.record;
    let authorized_machine = entry
        .dispatched_attachment
        .as_ref()
        .map_or(&run.target.machine_id, |saved| &saved.target.machine_id);
    if authorized_machine != machine {
        return Ok(RunReportResult::WrongMachine);
    }
    if let (Some(saved), Some(caller_enrollment)) =
        (entry.dispatched_attachment.as_ref(), enrollment)
        && let Some(saved_enrollment) = saved.enrollment_id.as_deref()
        && saved_enrollment != caller_enrollment
    {
        return Ok(RunReportResult::WrongMachine);
    }
    let key = outcome.key(attempt);
    if let Some(saved) = repository.recorded_report(run_id, &key).await? {
        let saved: RunOutcome = decode_json(&saved, "run report")?;
        return Ok(if saved == outcome {
            RunReportResult::AlreadyRecorded
        } else {
            RunReportResult::StaleAttempt
        });
    }
    if run.retry_count != attempt {
        return Ok(RunReportResult::StaleAttempt);
    }
    // While an attempt is still `Starting`, a retired/moved/ABA old attachment
    // MUST NOT promote it into `Running` (or reject it into `Retrying`); it must
    // remain `Starting` and settle to `StartUnconfirmed` at the takeup deadline.
    // Once Central already recorded `Running`, the original holder's settlement
    // (`TurnFinished` / `TurnFailed`) remains authorized above.
    if matches!(run.state, crate::ScheduleRunState::Starting { .. })
        && let Some(central_session_id) = entry.target_central_session_id.as_ref()
    {
        let Some(saved) = entry.dispatched_attachment.as_ref() else {
            return Ok(RunReportResult::StaleAttempt);
        };
        let Some(live) = repository
            .resolve_live_session_attachment(central_session_id)
            .await?
        else {
            return Ok(RunReportResult::StaleAttempt);
        };
        if &live != saved {
            return Ok(RunReportResult::StaleAttempt);
        }
    }
    let Some((next, _)) = checked(ScheduleRunMachine::transition(
        &run,
        outcome.event(attempt),
        context,
    ))?
    else {
        return Ok(RunReportResult::StaleAttempt);
    };
    let event_id: ChangeId = mint(context.ids).map_err(|_| StoreFailure::Unavailable)?;
    let payload = json(&outcome, "run report")?;
    repository
        .save_run(
            Some(&run),
            &next,
            entry.target_central_session_id.as_ref(),
            entry.dispatched_attachment.as_ref(),
        )
        .await?;
    repository
        .save_report(
            run_id,
            key,
            payload,
            context.now,
            event_id.as_str().to_owned(),
        )
        .await?;
    Ok(RunReportResult::Recorded)
}
