#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Schedule admission (timing on the five-minute grid, the required end), own-thread
//! ownership (owner, 23 November), who may change a schedule, the 60-day cleanup, and the
//! occurrence arithmetic the schedule machine shares with admission.
use crate::s4b_run_model::ScheduleRunRecord;
use crate::s4b_schedule_model::{
    GRID_SECONDS, ScheduleActor, ScheduleCreator, ScheduleDefinition, ScheduleEnd,
    ScheduleLifecycleState, ScheduleRecord, ScheduleRefusal, ThreadOwnership, mint,
};
use crate::timing::{first_due, valid_rule};
use central_engine_model::{
    CENTRAL_RECORD_RETENTION_MILLIS, Context, EngineTime, aligned_at_or_after, on_five_minute_grid,
    supported_time,
};
use chrono::Duration;
use workspace_ids::SessionRef;
use workspace_model::automation_timing::{TimingError, TimingRule};
use workspace_model::central_mail::TimingRequirement;

/// How far ahead a cron in a named time zone is checked for off-grid instants at admission.
/// Only the check is bounded; the schedule itself runs until its end.
const CRON_GRID_CHECK_SECONDS: i64 = 604_800;

/// Applies every admission rule to a new schedule, then mints its identity.
///
/// `existing` is every stored schedule on the request's target session, in any state.
pub fn admit_schedule<'stored>(
    definition: ScheduleDefinition,
    existing: impl IntoIterator<Item = &'stored ScheduleRecord>,
    context: &mut Context<'_>,
) -> Result<ScheduleRecord, ScheduleRefusal> {
    let created_at = context.now;
    let (anchor_at, first_due_at) =
        admit_timing(&definition.timing, definition.ends_at, created_at)?;
    check_thread_ownership(&definition.target, definition.ownership, existing)?;
    use workspace_model::s4b_schedule_wire::RunSessionMode;
    let schedule = ScheduleRecord {
        catch_up_on_reconnect: false,
        instruction_template_id: None,
        instruction_revision: None,
        fresh_launch: None,
        run_session_mode: match definition.ownership {
            ThreadOwnership::OwnThread => RunSessionMode::OwnThread,
            ThreadOwnership::ExistingSession => RunSessionMode::ExistingSession,
        },
        schedule_id: mint(context.ids)?,
        target: definition.target,
        ownership: definition.ownership,
        timing: definition.timing,
        instruction: definition.instruction,
        run_timeout: definition.run_timeout,
        state: ScheduleLifecycleState::Active,
        creator: definition.caller.as_creator(),
        created_at,
        anchor_at,
        next_due_at: Some(first_due_at),
        evaluated_through_at: None,
        ends_at: definition.ends_at,
        updated_at: created_at,
    };
    schedule.check()?;
    Ok(schedule)
}

/// A schedule's anchor and first occurrence, or the refusal naming the field. Off-grid times
/// are refused, never rounded; a schedule has no lifetime cap.
pub fn admit_timing(
    timing: &TimingRule,
    ends_at: ScheduleEnd,
    created_at: EngineTime,
) -> Result<(EngineTime, EngineTime), ScheduleRefusal> {
    let field = timing_field(timing);
    let grid = || ScheduleRefusal::timing(field, TimingRequirement::FiveMinuteGrid);
    match timing {
        TimingRule::At { at } => {
            if !supported_time(*at) {
                return Err(ScheduleRefusal::out_of_range(field));
            }
            if !on_five_minute_grid(*at) {
                return Err(grid());
            }
            if *at <= created_at {
                return Err(ScheduleRefusal::timing(
                    field,
                    TimingRequirement::FutureTime,
                ));
            }
        }
        TimingRule::After { seconds } | TimingRule::Interval { seconds } => {
            if *seconds == 0 || *seconds % GRID_SECONDS != 0 {
                return Err(grid());
            }
        }
        TimingRule::Cron { .. } => {}
    }
    let anchor_at = aligned_at_or_after(created_at, GRID_SECONDS)
        .ok_or_else(|| ScheduleRefusal::out_of_range("anchorAt"))?;
    let first = first_due(timing, created_at)
        .map_err(|error| refusal(timing, &error))?
        .ok_or(ScheduleRefusal::NoOccurrence {})?;
    if !supported_time(first) {
        return Err(ScheduleRefusal::out_of_range("nextDueAt"));
    }
    let check_until = created_at
        .checked_add_signed(Duration::seconds(CRON_GRID_CHECK_SECONDS))
        .ok_or_else(|| ScheduleRefusal::out_of_range(field))?;
    let check_until = match ends_at {
        ScheduleEnd::None {} => check_until,
        ScheduleEnd::At { at } => at.min(check_until),
    };
    if !valid_rule(timing, created_at, check_until).map_err(|error| refusal(timing, &error))?
        || !on_five_minute_grid(first)
    {
        return Err(grid());
    }
    if let ScheduleEnd::At { at } = ends_at {
        if !supported_time(at) {
            return Err(ScheduleRefusal::out_of_range("endsAt"));
        }
        if !on_five_minute_grid(at) {
            return Err(ScheduleRefusal::timing(
                "endsAt",
                TimingRequirement::FiveMinuteGrid,
            ));
        }
        if at <= created_at {
            return Err(ScheduleRefusal::invalid("endsAt"));
        }
        if at < first {
            return Err(ScheduleRefusal::NoOccurrence {});
        }
    }
    Ok((anchor_at, first))
}

/// Own-thread ownership (owner, 23 November): a schedule's own thread belongs to it alone,
/// whatever its state, so no other schedule may target it; an own-thread schedule needs a
/// session no schedule targets yet; an ordinary session may have any number of schedules.
pub fn check_thread_ownership<'stored>(
    target: &SessionRef,
    ownership: ThreadOwnership,
    existing: impl IntoIterator<Item = &'stored ScheduleRecord>,
) -> Result<(), ScheduleRefusal> {
    let on_target: Vec<&ScheduleRecord> = existing
        .into_iter()
        .filter(|schedule| &schedule.target == target)
        .collect();
    let owner = on_target.iter().find(|schedule| match schedule.ownership {
        ThreadOwnership::OwnThread => true,
        ThreadOwnership::ExistingSession => false,
    });
    if let Some(owner) = owner {
        return Err(ScheduleRefusal::ThreadOwnedBySchedule {
            schedule_id: owner.schedule_id.clone(),
        });
    }
    match (ownership, on_target.first()) {
        (ThreadOwnership::OwnThread, Some(other)) => Err(ScheduleRefusal::ThreadHasSchedule {
            schedule_id: other.schedule_id.clone(),
        }),
        (ThreadOwnership::OwnThread, None) | (ThreadOwnership::ExistingSession, _) => Ok(()),
    }
}

/// Only the schedule's creator, its target session or a person with owner rights may change,
/// disable or enable it.
pub fn can_mutate_schedule(
    actor: &ScheduleActor,
    schedule: &ScheduleRecord,
) -> Result<(), ScheduleRefusal> {
    let allowed = match (actor, &schedule.creator) {
        (
            ScheduleActor::Owner { .. },
            ScheduleCreator::Session { .. } | ScheduleCreator::Person { .. },
        ) => true,
        (ScheduleActor::Session { session }, ScheduleCreator::Session { session: creator }) => {
            session == creator || session == &schedule.target
        }
        (ScheduleActor::Session { session }, ScheduleCreator::Person { .. }) => {
            session == &schedule.target
        }
        (ScheduleActor::Person { person_id }, ScheduleCreator::Person { person_id: creator }) => {
            person_id == creator
        }
        (ScheduleActor::Person { .. }, ScheduleCreator::Session { .. }) => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(ScheduleRefusal::NotAuthorized {})
    }
}

fn retention() -> Duration {
    Duration::milliseconds(CENTRAL_RECORD_RETENTION_MILLIS)
}

/// A run's row is removed 60 days after it ended; a run that has not ended is never removed.
#[must_use]
pub fn is_run_retention_eligible(run: &ScheduleRunRecord, now: EngineTime) -> bool {
    run.state
        .ended_at()
        .and_then(|ended| ended.checked_add_signed(retention()))
        .is_some_and(|due| now >= due)
}

/// A finished schedule is removed 60 days after it finished. An active schedule is never
/// removed, and neither is a disabled one, which can still be enabled and still owns its thread.
#[must_use]
pub fn is_schedule_retention_eligible(schedule: &ScheduleRecord, now: EngineTime) -> bool {
    match schedule.state {
        ScheduleLifecycleState::Active | ScheduleLifecycleState::Disabled => false,
        ScheduleLifecycleState::Finished => schedule
            .updated_at
            .checked_add_signed(retention())
            .is_some_and(|due| now >= due),
    }
}

/// The schedule's first occurrence strictly after `boundary` that is within its end, checked
/// against the grid; `None` when it has no more.
pub(crate) fn occurrence_after(
    schedule: &ScheduleRecord,
    boundary: EngineTime,
) -> Result<Option<EngineTime>, ScheduleRefusal> {
    let timing = &schedule.timing;
    let next = timing
        .next_due(schedule.anchor_at, Some(boundary))
        .map_err(|error| refusal(timing, &error))?
        .filter(|due| schedule.ends_at.allows(*due));
    match next {
        Some(due) if !supported_time(due) => Err(ScheduleRefusal::out_of_range("nextDueAt")),
        Some(due) if !on_five_minute_grid(due) => Err(ScheduleRefusal::timing(
            timing_field(timing),
            TimingRequirement::FiveMinuteGrid,
        )),
        Some(_) | None => Ok(next),
    }
}

fn timing_field(timing: &TimingRule) -> &'static str {
    match timing {
        TimingRule::At { .. } => "timing.at",
        TimingRule::After { .. } | TimingRule::Interval { .. } => "timing.seconds",
        TimingRule::Cron { .. } => "timing.expression",
    }
}

fn refusal(timing: &TimingRule, error: &TimingError) -> ScheduleRefusal {
    let field = timing_field(timing);
    match (error, timing) {
        (TimingError::InvalidDuration, _) => ScheduleRefusal::invalid(field),
        (TimingError::InvalidCron, _) => ScheduleRefusal::invalid("timing.expression"),
        (TimingError::InvalidTimezone, _) => ScheduleRefusal::invalid("timing.timezone"),
        // A valid cron the calendar never satisfies (for example 30 February) has no occurrence.
        (TimingError::OutOfRange, TimingRule::Cron { .. }) => ScheduleRefusal::NoOccurrence {},
        (
            TimingError::OutOfRange,
            TimingRule::At { .. } | TimingRule::After { .. } | TimingRule::Interval { .. },
        ) => ScheduleRefusal::out_of_range(field),
    }
}

#[cfg(test)]
#[path = "s4b_schedule_rules_test.rs"]
mod tests;
