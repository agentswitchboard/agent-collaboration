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
use workspace_ids::{AutomationId, CentralSessionId, MachineId, SessionRef};

use crate::s4b_schedule_repository::ScheduleRepository;
use crate::s4b_schedule_store_rows::{DispatchedRunAttachment, StoredRunEntry};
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
        dispatched_attachment: Option<Box<DispatchedRunAttachment>>,
    },
}

/// Authoritative classification of a failed schedule start dispatch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StartDispatchFailure {
    /// Proved before any wire write that the initial offer never reached the Mac.
    /// Deliberately allows a genuinely undelivered first start to enter `Retrying`
    /// even if the session has since moved to another attachment.
    UnsentFirstOffer {
        reason: StartFailureReason,
        dispatched_attachment: Option<DispatchedRunAttachment>,
    },
    /// Mac-originated admission refusal (such as `CapacityFull`) returned over
    /// the link for a start that crossed the wire. Authorized to mutate a
    /// `Starting` run only while the original dispatched attachment still
    /// matches both the persisted attempt and the session's live attachment.
    MacAdmissionRefused {
        reason: StartFailureReason,
        replied_attachment: DispatchedRunAttachment,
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
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let Some(entry) = repository.schedule_entry(id).await? else {
        return Ok(ScheduleDueResult::Stale);
    };
    let schedule = entry.record;
    let target_central_session_id = entry.target_central_session_id;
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
            dispatched_attachment: None,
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
    for predecessor_entry in repository.unended_runs(id).await? {
        let predecessor = predecessor_entry.record;
        if predecessor.due_at < occurrence && predecessor_spanned_mark(&predecessor, occurrence) {
            previous_run = PreviousRun::NotEnded;
        }
        if let Some(event) = expired_predecessor_event(&predecessor, context.now) {
            let (settled, _) =
                checked(ScheduleRunMachine::transition(&predecessor, event, context))?
                    .ok_or_else(|| corrupt("expired schedule predecessor"))?;
            repository
                .save_run(
                    Some(&predecessor),
                    &settled,
                    predecessor_entry.target_central_session_id.as_ref(),
                    predecessor_entry.dispatched_attachment.as_ref(),
                )
                .await?;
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
    let mut dispatched_attachment = None;
    let mut recorded_run = false;
    for effect in effects {
        match effect {
            ScheduleEffect::RecordRun(run) => {
                let (mac, live_attachment) = resolve_dispatch_attachment(
                    repository,
                    target_central_session_id.as_ref(),
                    &run.target,
                    connected,
                )
                .await?;
                let event = ScheduleRunEvent::DispatchAttempt { mac };
                let (next, effects) =
                    checked(ScheduleRunMachine::transition(&run, event, context))?
                        .ok_or_else(|| corrupt("new schedule run"))?;
                let dispatched_start =
                    run_start(effects, live_attachment.as_ref().map(|d| &d.target));
                let recorded_attachment = dispatched_start.as_ref().and(live_attachment.as_ref());
                repository
                    .save_run(
                        None,
                        &next,
                        target_central_session_id.as_ref(),
                        recorded_attachment,
                    )
                    .await?;
                dispatched_attachment = recorded_attachment.cloned().map(Box::new);
                start = dispatched_start;
                recorded_run = true;
            }
            ScheduleEffect::RecordMissedRun(run) => {
                repository
                    .save_run(None, &run, target_central_session_id.as_ref(), None)
                    .await?;
                recorded_run = true;
            }
            ScheduleEffect::ScheduleAt(_) | ScheduleEffect::ClearSchedule => {}
        }
    }
    repository
        .save_schedule(Some(&schedule), &next, target_central_session_id.as_ref())
        .await?;
    Ok(ScheduleDueResult::Applied {
        recorded_run,
        start,
        dispatched_attachment,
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
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let Some(entry) = repository.run_entry(id.as_str()).await? else {
        return Ok(ScheduleDueResult::Stale);
    };
    let run = entry.record;
    if projected_run_due(&run)? != Some(occurrence) {
        return Ok(ScheduleDueResult::Stale);
    }
    let (event, live_attachment) = match run.state {
        ScheduleRunState::Due {} => {
            let (mac, live_attachment) = resolve_dispatch_attachment(
                repository,
                entry.target_central_session_id.as_ref(),
                &run.target,
                connected,
            )
            .await?;
            (ScheduleRunEvent::DispatchAttempt { mac }, live_attachment)
        }
        ScheduleRunState::Retrying { .. } => {
            let (mac, live_attachment) = resolve_dispatch_attachment(
                repository,
                entry.target_central_session_id.as_ref(),
                &run.target,
                connected,
            )
            .await?;
            (
                ScheduleRunEvent::RetryDue {
                    mark: occurrence,
                    mac,
                },
                live_attachment,
            )
        }
        ScheduleRunState::Running { timeout_at, .. } => {
            (ScheduleRunEvent::TimeoutDue { at: timeout_at }, None)
        }
        ScheduleRunState::Starting { .. } => {
            // An unconfirmed Starting attempt may only redispatch to the exact
            // attachment (machine, enrollment, agent session, and generation)
            // that originally received the attempt. If the session moved,
            // detached, or returned at a newer generation, report Offline so
            // no duplicate actionable start is sent and StartUnconfirmed settles
            // once the existing takeup deadline passes.
            let (mac, live_attachment) = resolve_starting_recovery_attachment(
                repository,
                entry.target_central_session_id.as_ref(),
                entry.dispatched_attachment.as_ref(),
                &run.target,
                connected,
            )
            .await?;
            (ScheduleRunEvent::RecoverStart { mac }, live_attachment)
        }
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
                dispatched_attachment: None,
            });
        }
    };
    let Some((next, effects)) = checked(ScheduleRunMachine::transition(&run, event, context))?
    else {
        return Ok(ScheduleDueResult::Stale);
    };
    let dispatched_start = run_start(effects, live_attachment.as_ref().map(|d| &d.target));
    let start_attachment = dispatched_start.as_ref().and(live_attachment.as_ref());
    let persisted_attachment = start_attachment.or(entry.dispatched_attachment.as_ref());
    repository
        .save_run(
            Some(&run),
            &next,
            entry.target_central_session_id.as_ref(),
            persisted_attachment,
        )
        .await?;
    Ok(ScheduleDueResult::Applied {
        recorded_run: false,
        start: dispatched_start,
        dispatched_attachment: start_attachment.cloned().map(Box::new),
    })
}

fn attachment_matches_saved(
    caller: &DispatchedRunAttachment,
    saved: &DispatchedRunAttachment,
) -> bool {
    if caller.target != saved.target {
        return false;
    }
    if let Some(saved_enrollment) = saved.enrollment_id.as_deref()
        && caller.enrollment_id.as_deref() != Some(saved_enrollment)
    {
        return false;
    }
    if let Some(caller_generation) = caller.attachment_generation
        && saved.attachment_generation != Some(caller_generation)
    {
        return false;
    }
    true
}

/// Shared applying check for `Starting` schedule-run effects that depend on a
/// Mac socket or reply: first wire write, typed outcome report while `Starting`,
/// and Mac-originated admission refusal (`CapacityFull`).
pub(crate) async fn starting_attempt_matches_current_attachment<T: CentralTransaction>(
    repository: &mut ScheduleRepository<'_, T>,
    entry: &StoredRunEntry,
    attempt: StartAttempt,
    caller_attachment: Option<&DispatchedRunAttachment>,
) -> Result<bool, StoreFailure>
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
    let ScheduleRunState::Starting {
        attempt: stored_attempt,
    } = entry.record.state
    else {
        return Ok(false);
    };
    if stored_attempt != attempt {
        return Ok(false);
    }
    if let Some(central_session_id) = entry.target_central_session_id.as_ref() {
        let Some(saved) = entry.dispatched_attachment.as_ref() else {
            return Ok(false);
        };
        if let Some(caller) = caller_attachment
            && !attachment_matches_saved(caller, saved)
        {
            return Ok(false);
        }
        let Some(live) = repository
            .resolve_live_session_attachment(central_session_id)
            .await?
        else {
            return Ok(false);
        };
        return Ok(&live == saved);
    }
    if let Some(caller) = caller_attachment {
        if entry.record.target != caller.target {
            return Ok(false);
        }
        if let Some(saved) = entry.dispatched_attachment.as_ref()
            && !attachment_matches_saved(caller, saved)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) async fn schedule_start_is_owed<T: CentralTransaction>(
    repository: &mut ScheduleRepository<'_, T>,
    id: &ScheduleRunId,
    attempt: StartAttempt,
    machine: &MachineId,
    enrollment: &str,
    session_id: &workspace_ids::SessionId,
) -> Result<bool, StoreFailure>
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
    let Some(entry) = repository.run_entry(id.as_str()).await? else {
        return Ok(false);
    };
    let caller = DispatchedRunAttachment {
        target: SessionRef {
            machine_id: machine.clone(),
            session_id: session_id.clone(),
        },
        enrollment_id: Some(enrollment.to_owned()),
        attachment_generation: None,
    };
    starting_attempt_matches_current_attachment(repository, &entry, attempt, Some(&caller)).await
}

pub(crate) async fn record_start_dispatch_failed<T: CentralTransaction>(
    repository: &mut ScheduleRepository<'_, T>,
    id: &ScheduleRunId,
    attempt: StartAttempt,
    failure: StartDispatchFailure,
    context: &mut Context<'_>,
) -> Result<(), StoreFailure>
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
    let Some(entry) = repository.run_entry(id.as_str()).await? else {
        return Ok(());
    };
    let reason = match failure {
        StartDispatchFailure::UnsentFirstOffer {
            reason,
            dispatched_attachment,
        } => {
            if !matches!(
                entry.record.state,
                ScheduleRunState::Starting { attempt: stored } if stored == attempt
            ) {
                return Ok(());
            }
            if let Some(expected) = dispatched_attachment.as_ref()
                && entry.dispatched_attachment.as_ref() != Some(expected)
            {
                return Ok(());
            }
            reason
        }
        StartDispatchFailure::MacAdmissionRefused {
            reason,
            replied_attachment,
        } => {
            if !starting_attempt_matches_current_attachment(
                repository,
                &entry,
                attempt,
                Some(&replied_attachment),
            )
            .await?
            {
                return Ok(());
            }
            reason
        }
    };
    let run = entry.record;
    let event = ScheduleRunEvent::StartRejected { attempt, reason };
    if let Some((next, _)) = checked(ScheduleRunMachine::transition(&run, event, context))? {
        repository
            .save_run(
                Some(&run),
                &next,
                entry.target_central_session_id.as_ref(),
                entry.dispatched_attachment.as_ref(),
            )
            .await?;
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

async fn resolve_dispatch_attachment<T: CentralTransaction>(
    repository: &mut ScheduleRepository<'_, T>,
    target_central_session_id: Option<&CentralSessionId>,
    fallback: &SessionRef,
    connected: &(dyn Fn(&MachineId) -> bool + Sync),
) -> Result<(MacConnection, Option<DispatchedRunAttachment>), StoreFailure>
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
    let attachment = match target_central_session_id {
        Some(central_id) => match repository
            .resolve_live_session_attachment(central_id)
            .await?
        {
            Some(live) => live,
            None => return Ok((MacConnection::Offline, None)),
        },
        None => DispatchedRunAttachment {
            target: fallback.clone(),
            enrollment_id: None,
            attachment_generation: None,
        },
    };
    let mac = connection(connected, &attachment.target.machine_id);
    Ok((mac, Some(attachment)))
}

async fn resolve_starting_recovery_attachment<T: CentralTransaction>(
    repository: &mut ScheduleRepository<'_, T>,
    target_central_session_id: Option<&CentralSessionId>,
    dispatched_attachment: Option<&DispatchedRunAttachment>,
    fallback: &SessionRef,
    connected: &(dyn Fn(&MachineId) -> bool + Sync),
) -> Result<(MacConnection, Option<DispatchedRunAttachment>), StoreFailure>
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
    match target_central_session_id {
        Some(central_id) => {
            let Some(saved) = dispatched_attachment else {
                return Ok((MacConnection::Offline, None));
            };
            let live = repository
                .resolve_live_session_attachment(central_id)
                .await?;
            if live.as_ref() != Some(saved) {
                return Ok((MacConnection::Offline, None));
            }
            let mac = connection(connected, &saved.target.machine_id);
            Ok((mac, Some(saved.clone())))
        }
        None => {
            let target = dispatched_attachment.map_or(fallback, |saved| &saved.target);
            let mac = connection(connected, &target.machine_id);
            Ok((
                mac,
                Some(DispatchedRunAttachment {
                    target: target.clone(),
                    enrollment_id: None,
                    attachment_generation: None,
                }),
            ))
        }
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

fn run_start(
    effects: Vec<ScheduleRunEffect>,
    live_target: Option<&SessionRef>,
) -> Option<RunStart> {
    effects.into_iter().find_map(|effect| match effect {
        ScheduleRunEffect::SendStartToMac(mut start) => {
            if let Some(target) = live_target {
                start.target = target.clone();
            }
            Some(start)
        }
        ScheduleRunEffect::ScheduleRetryAt(_)
        | ScheduleRunEffect::ScheduleTimeoutAt(_)
        | ScheduleRunEffect::ScheduleRecoveryAt(_)
        | ScheduleRunEffect::ClearSchedule => None,
    })
}
