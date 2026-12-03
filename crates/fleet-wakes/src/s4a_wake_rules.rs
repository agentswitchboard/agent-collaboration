#![deny(clippy::wildcard_enum_match_arm)]
//! Wake admission (R2 timing on the five-minute grid, R3 time limits, R4 one wake per
//! session) and the occurrence arithmetic the wake machine shares with it.
use crate::s4a_wake_model::{
    AdmittedWake, OnExistingWake, TrackedWake, WakeAdmissionRequest, WakeCreator, WakeRefusal,
    WakeRepetition, mint,
};
use central_engine_model::{
    Context, EngineTime, aligned_at_or_after, on_five_minute_grid, supported_time,
};
use chrono::Duration;
use workspace_ids::{SessionRef, WakeId};
use workspace_model::automation_timing::{ExpiryRule, TimingError, TimingRule};
use workspace_model::central_mail::TimingRequirement;

/// The UTC grid every due time sits on.
pub const GRID_SECONDS: u32 = 300;
/// A one-shot may be due at most this long after it is created.
pub const ONE_SHOT_HORIZON_SECONDS: u32 = 604_800;
/// A one-shot ends at most this long after its due time, and by default exactly then.
pub const ONE_SHOT_GRACE_SECONDS: u32 = 86_400;
/// A repeating wake ends at most this long after it is created.
pub const REPEATING_LIFETIME_SECONDS: u32 = 604_800;

/// The wake that holds a target session's one slot (Active or Paused).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WakeSlotHolder {
    pub wake_id: WakeId,
    pub creator: WakeCreator,
    pub target: SessionRef,
}

impl WakeSlotHolder {
    /// The slot holder this wake is, when it still holds its target's slot.
    #[must_use]
    pub fn of(wake: &TrackedWake) -> Option<Self> {
        wake.state.holds_slot().then(|| Self {
            wake_id: wake.definition.wake_id.clone(),
            creator: wake.definition.creator.clone(),
            target: wake.definition.message.target.clone(),
        })
    }
}

/// An admitted wake, and the slot holder it replaces (to be cancelled in the same batch).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WakeAdmission {
    pub wake: TrackedWake,
    pub replaces: Option<WakeId>,
}

/// Applies every admission rule, then mints the wake's identity.
///
/// `slot` is the target session's current Active or Paused wake, if any.
pub fn admit_wake(
    request: WakeAdmissionRequest,
    slot: Option<&WakeSlotHolder>,
    context: &mut Context<'_>,
) -> Result<WakeAdmission, WakeRefusal> {
    let created_at = context.now;
    let (first_due_at, expires_at) = admit_timing(&request.timing, &request.expiry, created_at)?;
    let replaces = claim_slot(&request, slot)?;
    let wake_id = mint(context.ids)?;
    let definition = AdmittedWake {
        wake_id,
        creator: request.caller.as_creator(),
        message: request.message,
        timing: request.timing,
        created_at,
        first_due_at,
        expires_at,
    };
    Ok(WakeAdmission {
        wake: TrackedWake::admitted(definition),
        replaces,
    })
}

/// R4: a taken slot is refused, naming its wake and creator, unless the request replaces
/// it and comes from that creator, the target session or the owner.
fn claim_slot(
    request: &WakeAdmissionRequest,
    slot: Option<&WakeSlotHolder>,
) -> Result<Option<WakeId>, WakeRefusal> {
    let Some(holder) = slot else {
        return Ok(None);
    };
    let exists = || WakeRefusal::WakeExists {
        existing_wake_id: holder.wake_id.clone(),
        creator: holder.creator.clone(),
    };
    match request.on_existing {
        OnExistingWake::Refuse => Err(exists()),
        OnExistingWake::Replace => {
            if request.caller.may_manage(&holder.creator, &holder.target) {
                Ok(Some(holder.wake_id.clone()))
            } else {
                Err(exists())
            }
        }
    }
}

/// R2 and R3: the first due time and the exclusive end, or the refusal naming the field.
pub fn admit_timing(
    timing: &TimingRule,
    expiry: &ExpiryRule,
    created_at: EngineTime,
) -> Result<(EngineTime, EngineTime), WakeRefusal> {
    let field = timing_field(timing);
    check_timing_shape(timing, created_at)?;
    let first = first_occurrence(timing, created_at).map_err(|error| refusal(timing, &error))?;
    if !supported_time(first) {
        return Err(WakeRefusal::out_of_range(field));
    }
    match WakeRepetition::of(timing) {
        WakeRepetition::OneShot => {
            if seconds_between(created_at, first) > i64::from(ONE_SHOT_HORIZON_SECONDS) {
                return Err(WakeRefusal::timing(
                    field,
                    TimingRequirement::WithinSevenDays,
                ));
            }
            let expires_at = match explicit_expiry(expiry, created_at)? {
                None => plus_seconds(first, ONE_SHOT_GRACE_SECONDS)
                    .ok_or_else(|| WakeRefusal::out_of_range(field))?,
                Some((at, expiry_field)) => {
                    bounded_end(at, first, ONE_SHOT_GRACE_SECONDS, expiry_field)?
                }
            };
            Ok((first, expires_at))
        }
        WakeRepetition::Repeating => {
            let Some((at, expiry_field)) = explicit_expiry(expiry, created_at)? else {
                return Err(WakeRefusal::ExpiryRequired);
            };
            let expires_at = bounded_end(at, created_at, REPEATING_LIFETIME_SECONDS, expiry_field)?;
            if !every_occurrence_on_grid(timing, created_at, first, expires_at)
                .map_err(|error| refusal(timing, &error))?
            {
                return Err(WakeRefusal::timing(
                    field,
                    TimingRequirement::FiveMinuteGrid,
                ));
            }
            if first >= expires_at {
                return Err(WakeRefusal::NoOccurrence);
            }
            Ok((first, expires_at))
        }
    }
}

/// Whether a stored wake's timing, first due time and end are ones admission could have
/// written when the wake was created at `created_at` (R2, R3): a whole number of grid steps,
/// the first occurrence admission computes, on the grid, and an end inside its bound. A cron's
/// later occurrences are checked at admission; a stored row is held to its first.
pub(crate) fn admitted_timing_holds(
    timing: &TimingRule,
    created_at: EngineTime,
    first_due_at: EngineTime,
    expires_at: EngineTime,
) -> bool {
    if check_timing_shape(timing, created_at).is_err()
        || first_occurrence(timing, created_at).ok() != Some(first_due_at)
        || !on_five_minute_grid(first_due_at)
        || !supported_time(expires_at)
        || first_due_at >= expires_at
    {
        return false;
    }
    match WakeRepetition::of(timing) {
        WakeRepetition::OneShot => {
            seconds_between(created_at, first_due_at) <= i64::from(ONE_SHOT_HORIZON_SECONDS)
                && plus_seconds(first_due_at, ONE_SHOT_GRACE_SECONDS)
                    .is_some_and(|latest| expires_at <= latest)
        }
        WakeRepetition::Repeating => plus_seconds(created_at, REPEATING_LIFETIME_SECONDS)
            .is_some_and(|latest| expires_at <= latest),
    }
}

fn check_timing_shape(timing: &TimingRule, now: EngineTime) -> Result<(), WakeRefusal> {
    let field = timing_field(timing);
    match timing {
        TimingRule::At { at } => {
            if !supported_time(*at) {
                return Err(WakeRefusal::out_of_range(field));
            }
            if !on_five_minute_grid(*at) {
                return Err(WakeRefusal::timing(
                    field,
                    TimingRequirement::FiveMinuteGrid,
                ));
            }
            // D7 option A: an instant at or before now is refused, never fired late.
            if *at <= now {
                return Err(WakeRefusal::timing(field, TimingRequirement::FutureTime));
            }
            Ok(())
        }
        TimingRule::After { seconds } | TimingRule::Interval { seconds } => {
            if *seconds == 0 || *seconds % GRID_SECONDS != 0 {
                return Err(WakeRefusal::timing(
                    field,
                    TimingRequirement::FiveMinuteGrid,
                ));
            }
            if *seconds > ONE_SHOT_HORIZON_SECONDS {
                return Err(WakeRefusal::timing(
                    field,
                    TimingRequirement::WithinSevenDays,
                ));
            }
            Ok(())
        }
        TimingRule::Cron { timezone, .. } => {
            if timezone.is_empty() {
                return Err(WakeRefusal::invalid("timing.timezone"));
            }
            Ok(())
        }
    }
}

/// The explicit end and the field that named it; `None` when the request gave none.
fn explicit_expiry(
    expiry: &ExpiryRule,
    created_at: EngineTime,
) -> Result<Option<(EngineTime, &'static str)>, WakeRefusal> {
    let field = match expiry {
        ExpiryRule::None => return Ok(None),
        ExpiryRule::At { .. } => "expiry.at",
        ExpiryRule::After { .. } => "expiry.seconds",
    };
    let at = match expiry.resolve(created_at) {
        Ok(Some(at)) => at,
        Ok(None) => return Ok(None),
        Err(TimingError::OutOfRange) => return Err(WakeRefusal::out_of_range(field)),
        Err(
            TimingError::InvalidDuration | TimingError::InvalidCron | TimingError::InvalidTimezone,
        ) => return Err(WakeRefusal::invalid(field)),
    };
    if !supported_time(at) {
        return Err(WakeRefusal::out_of_range(field));
    }
    // A wake's times are stored to the millisecond. An end finer than that would be cut on
    // storage, possibly onto its own due time, so it is refused rather than stored altered.
    if !whole_milliseconds(at) {
        return Err(WakeRefusal::invalid(field));
    }
    Ok(Some((at, field)))
}

/// Whether `time` has no part finer than a millisecond, as every stored wake time is kept.
fn whole_milliseconds(time: EngineTime) -> bool {
    time.timestamp_subsec_nanos().is_multiple_of(1_000_000)
}

/// An explicit end must be after `start` and at most `max_seconds` after it.
fn bounded_end(
    at: EngineTime,
    start: EngineTime,
    max_seconds: u32,
    field: &str,
) -> Result<EngineTime, WakeRefusal> {
    if at <= start {
        return Err(WakeRefusal::invalid(field));
    }
    let latest =
        plus_seconds(start, max_seconds).ok_or_else(|| WakeRefusal::out_of_range(field))?;
    if at > latest {
        return Err(WakeRefusal::LifetimeTooLong { max_seconds });
    }
    Ok(at)
}

fn timing_field(timing: &TimingRule) -> &'static str {
    match timing {
        TimingRule::At { .. } => "timing.at",
        TimingRule::After { .. } | TimingRule::Interval { .. } => "timing.seconds",
        TimingRule::Cron { .. } => "timing.expression",
    }
}

fn refusal(timing: &TimingRule, error: &TimingError) -> WakeRefusal {
    let field = timing_field(timing);
    match (error, timing) {
        (TimingError::InvalidDuration, _) => {
            WakeRefusal::timing(field, TimingRequirement::FiveMinuteGrid)
        }
        (TimingError::InvalidCron, _) => WakeRefusal::invalid("timing.expression"),
        (TimingError::InvalidTimezone, _) => WakeRefusal::invalid("timing.timezone"),
        // A valid cron the calendar never satisfies (for example 30 February) has no
        // occurrence, as schedules answer; the cron search reports that as out of range.
        (TimingError::OutOfRange, TimingRule::Cron { .. }) => WakeRefusal::NoOccurrence,
        (
            TimingError::OutOfRange,
            TimingRule::At { .. } | TimingRule::After { .. } | TimingRule::Interval { .. },
        ) => WakeRefusal::out_of_range(field),
    }
}

/// Every cron occurrence before the end must be a UTC five-minute mark; relative timing is
/// aligned by construction.
fn every_occurrence_on_grid(
    timing: &TimingRule,
    created_at: EngineTime,
    first: EngineTime,
    expires_at: EngineTime,
) -> Result<bool, TimingError> {
    match timing {
        TimingRule::At { .. } | TimingRule::After { .. } | TimingRule::Interval { .. } => Ok(true),
        TimingRule::Cron { .. } => {
            let mut next = Some(first);
            while let Some(due) = next.filter(|due| *due < expires_at) {
                if !on_five_minute_grid(due) {
                    return Ok(false);
                }
                next = timing.next_due(created_at, Some(due))?;
            }
            Ok(true)
        }
    }
}

/// The first occurrence: an instant as given; a delay or interval counted from creation and
/// moved up to the next mark; a cron's first instant strictly after creation.
pub(crate) fn first_occurrence(
    timing: &TimingRule,
    created_at: EngineTime,
) -> Result<EngineTime, TimingError> {
    let due = timing
        .next_due(created_at, None)?
        .ok_or(TimingError::OutOfRange)?;
    match timing {
        TimingRule::After { .. } | TimingRule::Interval { .. } => {
            aligned_at_or_after(due, GRID_SECONDS).ok_or(TimingError::OutOfRange)
        }
        TimingRule::At { .. } | TimingRule::Cron { .. } => Ok(due),
    }
}

/// The wake's first occurrence at or after `from` and before its end. Intervals step from
/// the aligned first occurrence and are never converted to cron.
pub(crate) fn occurrence_at_or_after(
    wake: &AdmittedWake,
    from: EngineTime,
) -> Result<Option<EngineTime>, TimingError> {
    let first = wake.first_due_at;
    let due = if from <= first {
        Some(first)
    } else {
        match &wake.timing {
            TimingRule::At { .. } | TimingRule::After { .. } => None,
            TimingRule::Interval { seconds } => {
                // A step admission could never write is refused, never divided by.
                if *seconds == 0 || *seconds % GRID_SECONDS != 0 {
                    return Err(TimingError::InvalidDuration);
                }
                let step = i64::from(*seconds);
                let elapsed = from.signed_duration_since(first);
                let whole = elapsed.num_seconds();
                let partial = whole % step != 0 || elapsed.subsec_nanos() != 0;
                let steps = whole / step + i64::from(partial);
                let offset = steps.checked_mul(step).ok_or(TimingError::OutOfRange)?;
                Some(
                    first
                        .checked_add_signed(Duration::seconds(offset))
                        .ok_or(TimingError::OutOfRange)?,
                )
            }
            TimingRule::Cron { .. } => {
                let boundary = from
                    .checked_sub_signed(Duration::nanoseconds(1))
                    .ok_or(TimingError::OutOfRange)?;
                wake.timing.next_due(wake.created_at, Some(boundary))?
            }
        }
    };
    Ok(due.filter(|due| *due < wake.expires_at))
}

/// The wake's next occurrence strictly after `due` and before its end.
pub(crate) fn occurrence_after(
    wake: &AdmittedWake,
    due: EngineTime,
) -> Result<Option<EngineTime>, TimingError> {
    let after = due
        .checked_add_signed(Duration::nanoseconds(1))
        .ok_or(TimingError::OutOfRange)?;
    occurrence_at_or_after(wake, after)
}

fn plus_seconds(time: EngineTime, seconds: u32) -> Option<EngineTime> {
    time.checked_add_signed(Duration::seconds(i64::from(seconds)))
        .filter(|end| supported_time(*end))
}

fn seconds_between(start: EngineTime, end: EngineTime) -> i64 {
    let elapsed = end.signed_duration_since(start);
    elapsed.num_seconds() + i64::from(elapsed.subsec_nanos() > 0)
}

#[cfg(test)]
#[path = "s4a_wake_rules_test.rs"]
mod tests;
