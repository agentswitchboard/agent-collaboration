#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Applies a due schedule or run and returns the start to send after commit.

use crate::s4b_due_entries::projected_run_due;
use crate::s4b_run_model::retry_takeup_deadline;
use central_engine_model::{Context, EngineTime, Machine, TransitionError};
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type};
use workspace_ids::{AutomationId, MachineId};

use crate::s4b_schedule_repository::ScheduleRepository;
use crate::{
    MacConnection, PreviousRun, RunStart, ScheduleEffect, ScheduleEvent, ScheduleLifecycleState,
    ScheduleMachine, ScheduleRefusal, ScheduleRunEffect, ScheduleRunEvent, ScheduleRunId,
    ScheduleRunMachine, ScheduleRunState, StartAttempt, StartFailureReason,
};

pub enum ScheduleDueResult {
    Stale,
    Applied {
        recorded_run: bool,
        start: Option<RunStart>,
    },
}

pub(crate) async fn fire_schedule<T: CentralTransaction>(
    repository: &mut ScheduleRepository<'_, T>,
    id: &AutomationId,
    occurrence: EngineTime,
    connected: &(dyn Fn(&MachineId) -> bool + Sync),
    context: &mut Context<'_>,
) -> Result<ScheduleDueResult, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>: Type<T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let Some(schedule) = repository.schedule(id).await? else {
        return Ok(ScheduleDueResult::Stale);
    };
    if schedule.state == ScheduleLifecycleState::Finished {
        if repository.schedule_due(&schedule).await? != Some(occurrence)
            || !crate::is_schedule_retention_eligible(&schedule, context.now)
        {
            return Ok(ScheduleDueResult::Stale);
        }
        repository
            .remove_expired_schedule(&schedule, context.now)
            .await?;
        return Ok(ScheduleDueResult::Applied {
            recorded_run: false,
            start: None,
        });
    }
    if schedule.next_due_at != Some(occurrence) || context.now < occurrence {
        return Ok(ScheduleDueResult::Stale);
    }
    let mut previous_run = PreviousRun::Ended;
    if let Some(latest) = repository.latest_non_missed_run(id).await?
        && latest.due_at < occurrence
        && predecessor_spanned_mark(&latest, occurrence)
    {
        previous_run = PreviousRun::NotEnded;
    }
    for predecessor in repository.unended_runs(id).await? {
        if predecessor.due_at < occurrence && predecessor_spanned_mark(&predecessor, occurrence) {
            previous_run = PreviousRun::NotEnded;
        }
        if let Some(event) = expired_predecessor_event(&predecessor, context.now) {
            let (settled, _) =
                checked(ScheduleRunMachine::transition(&predecessor, event, context))?
                    .ok_or_else(|| corrupt("expired schedule predecessor"))?;
            repository.save_run(Some(&predecessor), &settled).await?;
        }
    }
    let event = ScheduleEvent::Due {
        occurrence,
        previous_run,
    };
    let Some((next, effects)) = checked(ScheduleMachine::transition(&schedule, event, context))?
    else {
        return Ok(ScheduleDueResult::Stale);
    };
    let mut start = None;
    let mut recorded_run = false;
    for effect in effects {
        match effect {
            ScheduleEffect::RecordRun(run) => {
                let mac = connection(connected, &run.target.machine_id);
                let event = ScheduleRunEvent::DispatchAttempt { mac };
                let (next, effects) =
                    checked(ScheduleRunMachine::transition(&run, event, context))?
                        .ok_or_else(|| corrupt("new schedule run"))?;
                repository.save_run(None, &next).await?;
                start = run_start(effects);
                recorded_run = true;
            }
            ScheduleEffect::RecordMissedRun(run) => {
                repository.save_run(None, &run).await?;
                recorded_run = true;
            }
            ScheduleEffect::ScheduleAt(_) | ScheduleEffect::ClearSchedule => {}
        }
    }
    repository.save_schedule(Some(&schedule), &next).await?;
    Ok(ScheduleDueResult::Applied {
        recorded_run,
        start,
    })
}

pub(crate) async fn progress_run<T: CentralTransaction>(
    repository: &mut ScheduleRepository<'_, T>,
    id: &ScheduleRunId,
    occurrence: EngineTime,
    connected: &(dyn Fn(&MachineId) -> bool + Sync),
    context: &mut Context<'_>,
) -> Result<ScheduleDueResult, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>: Type<T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let Some(run) = repository.run(id.as_str()).await? else {
        return Ok(ScheduleDueResult::Stale);
    };
    if projected_run_due(&run)? != Some(occurrence) {
        return Ok(ScheduleDueResult::Stale);
    }
    let mac = || connection(connected, &run.target.machine_id);
    let event = match run.state {
        ScheduleRunState::Due {} => ScheduleRunEvent::DispatchAttempt { mac: mac() },
        ScheduleRunState::Retrying { .. } => ScheduleRunEvent::RetryDue {
            mark: occurrence,
            mac: mac(),
        },
        ScheduleRunState::Running { timeout_at, .. } => {
            ScheduleRunEvent::TimeoutDue { at: timeout_at }
        }
        ScheduleRunState::Starting { .. } => ScheduleRunEvent::RecoverStart { mac: mac() },
        ScheduleRunState::Finished { .. }
        | ScheduleRunState::TimedOut { .. }
        | ScheduleRunState::Failed { .. }
        | ScheduleRunState::Missed { .. }
        | ScheduleRunState::StartUnconfirmed { .. } => {
            if !crate::is_run_retention_eligible(&run, context.now) {
                return Ok(ScheduleDueResult::Stale);
            }
            repository.remove_expired_run(&run, context.now).await?;
            return Ok(ScheduleDueResult::Applied {
                recorded_run: false,
                start: None,
            });
        }
    };
    let Some((next, effects)) = checked(ScheduleRunMachine::transition(&run, event, context))?
    else {
        return Ok(ScheduleDueResult::Stale);
    };
    repository.save_run(Some(&run), &next).await?;
    Ok(ScheduleDueResult::Applied {
        recorded_run: false,
        start: run_start(effects),
    })
}

pub(crate) async fn record_start_dispatch_failed<T: CentralTransaction>(
    repository: &mut ScheduleRepository<'_, T>,
    id: &ScheduleRunId,
    attempt: StartAttempt,
    reason: StartFailureReason,
    context: &mut Context<'_>,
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
    let Some(run) = repository.run(id.as_str()).await? else {
        return Ok(());
    };
    let event = ScheduleRunEvent::StartRejected { attempt, reason };
    if let Some((next, _)) = checked(ScheduleRunMachine::transition(&run, event, context))? {
        repository.save_run(Some(&run), &next).await?;
    }
    Ok(())
}

/// Whether a predecessor run was still active at `occurrence`, regardless of whether
/// Central already settled its timeout or completion before processing `occurrence`.
fn predecessor_spanned_mark(run: &crate::ScheduleRunRecord, occurrence: EngineTime) -> bool {
    let window_open =
        || retry_takeup_deadline(run.due_at).is_none_or(|closes| occurrence <= closes);
    match run.state {
        ScheduleRunState::Running { timeout_at, .. } => timeout_at > occurrence,
        ScheduleRunState::TimedOut { started_at, .. } => started_at
            .checked_add_signed(run.effective_timeout.duration())
            .is_none_or(|timeout_at| timeout_at > occurrence),
        ScheduleRunState::Finished { finished_at, .. }
        | ScheduleRunState::Failed { finished_at, .. } => finished_at > occurrence,
        ScheduleRunState::Due {}
        | ScheduleRunState::Starting { .. }
        | ScheduleRunState::Retrying { .. }
        | ScheduleRunState::StartUnconfirmed { .. } => window_open(),
        ScheduleRunState::Missed { .. } => false,
    }
}

fn expired_predecessor_event(
    run: &crate::ScheduleRunRecord,
    now: EngineTime,
) -> Option<ScheduleRunEvent> {
    let past_takeup = || retry_takeup_deadline(run.due_at).is_some_and(|closes| now > closes);
    match run.state {
        ScheduleRunState::Running { timeout_at, .. } if timeout_at <= now => {
            Some(ScheduleRunEvent::TimeoutDue { at: timeout_at })
        }
        ScheduleRunState::Starting { .. } if past_takeup() => {
            Some(ScheduleRunEvent::RecoverStart {
                mac: MacConnection::Offline,
            })
        }
        ScheduleRunState::Retrying { next_retry_at, .. } if past_takeup() => {
            Some(ScheduleRunEvent::RetryDue {
                mark: next_retry_at,
                mac: MacConnection::Offline,
            })
        }
        ScheduleRunState::Due {}
        | ScheduleRunState::Running { .. }
        | ScheduleRunState::Starting { .. }
        | ScheduleRunState::Retrying { .. }
        | ScheduleRunState::Finished { .. }
        | ScheduleRunState::TimedOut { .. }
        | ScheduleRunState::Failed { .. }
        | ScheduleRunState::Missed { .. }
        | ScheduleRunState::StartUnconfirmed { .. } => None,
    }
}

fn connection(
    connected: &(dyn Fn(&MachineId) -> bool + Sync),
    machine: &MachineId,
) -> MacConnection {
    if connected(machine) {
        MacConnection::Connected
    } else {
        MacConnection::Offline
    }
}

pub(crate) fn checked<Output>(
    step: Result<Output, TransitionError<ScheduleRefusal>>,
) -> Result<Option<Output>, StoreFailure> {
    match step {
        Ok(output) => Ok(Some(output)),
        Err(TransitionError::NotAllowed { .. } | TransitionError::Stale) => Ok(None),
        Err(TransitionError::Domain(ScheduleRefusal::InvalidIdentifier {})) => {
            Err(StoreFailure::Unavailable)
        }
        Err(TransitionError::Domain(_)) => Err(corrupt("schedule transition")),
    }
}

fn run_start(effects: Vec<ScheduleRunEffect>) -> Option<RunStart> {
    effects.into_iter().find_map(|effect| match effect {
        ScheduleRunEffect::SendStartToMac(start) => Some(start),
        ScheduleRunEffect::ScheduleRetryAt(_)
        | ScheduleRunEffect::ScheduleTimeoutAt(_)
        | ScheduleRunEffect::ScheduleRecoveryAt(_)
        | ScheduleRunEffect::ClearSchedule => None,
    })
}
