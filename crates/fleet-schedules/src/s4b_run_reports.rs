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
    Accepted {
        accepted_at: EngineTime,
    },
    StartFailed {
        reason: StartFailureReason,
    },
    Finished {},
    FinishedWithDetails {
        run_session_id: Option<workspace_ids::SessionId>,
        run_summary: Option<workspace_model::s4b_schedule_wire::RunSummaryText>,
    },
    ChildFailed {
        run_session_id: workspace_ids::SessionId,
        reason: RunFailureSummary,
    },
    Failed {
        reason: RunFailureSummary,
    },
}

impl RunOutcome {
    fn key(&self, attempt: StartAttempt) -> String {
        let kind = match self {
            Self::Accepted { .. } => "accepted",
            Self::StartFailed { .. } => "start_failed",
            Self::FinishedWithDetails { .. } | Self::Finished {} => "finished",
            Self::ChildFailed { .. } | Self::Failed { .. } => "failed",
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
            Self::FinishedWithDetails { .. } | Self::Finished {} => ScheduleRunEvent::TurnFinished,
            Self::ChildFailed { reason, .. } | Self::Failed { reason } => {
                ScheduleRunEvent::TurnFailed {
                    reason: reason.clone(),
                }
            }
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
    let authorized_machine = entry
        .dispatched_attachment
        .as_ref()
        .map_or(&entry.record.target.machine_id, |saved| {
            &saved.target.machine_id
        });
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
    if entry.record.retry_count != attempt {
        return Ok(RunReportResult::StaleAttempt);
    }
    // While an attempt is still `Starting`, a retired/moved/ABA old attachment
    // MUST NOT promote it into `Running` (or reject it into `Retrying`); it must
    // remain `Starting` and settle to `StartUnconfirmed` at the takeup deadline.
    // Once Central already recorded `Running`, the original holder's settlement
    // (`TurnFinished` / `TurnFailed`) remains authorized above.
    if matches!(entry.record.state, crate::ScheduleRunState::Starting { .. })
        && !crate::s4b_schedule_execution::starting_attempt_matches_current_attachment(
            repository, &entry, attempt, None,
        )
        .await?
    {
        return Ok(RunReportResult::StaleAttempt);
    }
    let run = entry.record;
    let Some((mut next, _)) = checked(ScheduleRunMachine::transition(
        &run,
        outcome.event(attempt),
        context,
    ))?
    else {
        return Ok(RunReportResult::StaleAttempt);
    };
    if matches!(
        next.state,
        crate::ScheduleRunState::Finished { .. } | crate::ScheduleRunState::Failed { .. }
    ) {
        let (child, summary) = match &outcome {
            RunOutcome::FinishedWithDetails {
                run_session_id,
                run_summary,
            } => (run_session_id.clone(), run_summary.clone()),
            RunOutcome::ChildFailed { run_session_id, .. } => (Some(run_session_id.clone()), None),
            RunOutcome::Finished {}
            | RunOutcome::Failed { .. }
            | RunOutcome::Accepted { .. }
            | RunOutcome::StartFailed { .. } => (None, None),
        };
        let schedule = repository
            .schedule(&run.schedule_id)
            .await?
            .ok_or(StoreFailure::Unavailable)?;
        if schedule.fresh_launch.is_some() != child.is_some()
            || child
                .as_ref()
                .is_some_and(|id| id == &run.target.session_id)
            || (child.is_some()
                && matches!(next.state, crate::ScheduleRunState::Finished { .. })
                && summary.is_none())
        {
            return Ok(RunReportResult::StaleAttempt);
        }
        next.run_session_id = child;
        next.run_summary = summary;
    }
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
