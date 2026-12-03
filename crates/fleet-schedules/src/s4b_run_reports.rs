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
    Option<i64>: Type<T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let Some(run) = repository.run(run_id.as_str()).await? else {
        return Ok(RunReportResult::UnknownRun);
    };
    if &run.target.machine_id != machine {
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
    repository.save_run(Some(&run), &next).await?;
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

pub(crate) async fn prune_retained_history<T: CentralTransaction>(
    repository: &mut ScheduleRepository<'_, T>,
    now: EngineTime,
) -> Result<(), StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>: Type<T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    use crate::s4b_schedule_repository::{read_failure, require_one};
    use crate::s4b_schedule_store_rows::{StoredRun, StoredSchedule};
    use crate::{is_run_retention_eligible, is_schedule_retention_eligible};
    use fleet_runtime_ports::stored_values::format_utc_millis;
    use sqlx::{query, query_as};

    let Some(cutoff) = now.checked_sub_signed(chrono::TimeDelta::milliseconds(
        central_engine_model::CENTRAL_RECORD_RETENTION_MILLIS,
    )) else {
        return Ok(());
    };
    let cutoff = format_utc_millis(cutoff);
    let runs = query_as::<_, StoredRun>(
        "SELECT r.*, s.target_machine_id AS owner_machine, s.target_session_id AS owner_session
         FROM automation_schedule_runs r LEFT JOIN automation_schedules s ON s.automation_id = r.schedule_id
         WHERE r.state IN ('finished','failed','timed_out','missed') AND r.updated_at <= ?",
    )
    .bind(cutoff.clone())
    .fetch_all(repository.tx.executor())
    .await
    .map_err(read_failure)?;
    for stored in runs {
        let run = stored.decode()?;
        if !is_run_retention_eligible(&run, now) {
            continue;
        }
        query("DELETE FROM automation_events WHERE automation_kind = 's4b_schedule_run' AND automation_id = ?")
            .bind(run.run_id.as_str().to_owned()).execute(repository.tx.executor()).await.map_err(read_failure)?;
        require_one::<T>(
            query("DELETE FROM automation_schedule_runs WHERE run_id = ?")
                .bind(run.run_id.as_str().to_owned())
                .execute(repository.tx.executor())
                .await,
        )?;
    }
    let schedules = query_as::<_, StoredSchedule>(
        "SELECT * FROM automation_schedules s
         WHERE schedule_kind = 's4b' AND state = 'finished' AND updated_at <= ?
         AND NOT EXISTS(SELECT 1 FROM automation_schedule_runs r WHERE r.schedule_id = s.automation_id)",
    )
    .bind(cutoff).fetch_all(repository.tx.executor()).await.map_err(read_failure)?;
    for stored in schedules {
        let schedule = stored.decode()?;
        if is_schedule_retention_eligible(&schedule, now) {
            require_one::<T>(query("DELETE FROM automation_schedules WHERE automation_id = ? AND schedule_kind = 's4b'")
                .bind(schedule.schedule_id.as_str().to_owned()).execute(repository.tx.executor()).await)?;
        }
    }
    Ok(())
}
