#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The S4b schedule machine: firing on its marks with one catch-up after downtime, one run at
//! a time, disable and enable without catching up disabled marks, edits that reach only future
//! runs, and the end (CO3): nothing fires after it. Pure: time and identifiers come in through
//! the context; runs are effects the driver records.
use crate::s4b_run_model::{MissedReason, ScheduleRunRecord, ScheduleRunState};
use crate::s4b_schedule_model::{
    RunTimeoutSeconds, ScheduleActor, ScheduleLifecycleState, ScheduleRecord, ScheduleRefusal, mint,
};
use crate::s4b_schedule_rules::{can_mutate_schedule, occurrence_after};
use central_engine_model::{
    Context, EngineTime, EventTag, Machine, MachineKind, StateTag, Transition, TransitionError,
};
use workspace_model::PostText;

pub struct ScheduleMachine;

impl StateTag for ScheduleRecord {
    fn state_tag(&self) -> &'static str {
        match self.state {
            ScheduleLifecycleState::Active => "active",
            ScheduleLifecycleState::Disabled => "disabled",
            ScheduleLifecycleState::Finished => "finished",
        }
    }
    fn is_terminal(&self) -> bool {
        match self.state {
            ScheduleLifecycleState::Active | ScheduleLifecycleState::Disabled => false,
            ScheduleLifecycleState::Finished => true,
        }
    }
}

/// Whether the schedule's previous run had ended when a mark came, as the driver read it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreviousRun {
    /// No earlier run, or every earlier run has ended.
    Ended,
    /// An earlier run is still due, starting, retrying or running.
    NotEnded,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScheduleEvent {
    /// The alarm for the stored next occurrence went off.
    Due {
        occurrence: EngineTime,
        previous_run: PreviousRun,
    },
    Disable {
        by: ScheduleActor,
    },
    Enable {
        by: ScheduleActor,
    },
    /// Changes the instruction of runs recorded from now on.
    UpdateInstruction {
        by: ScheduleActor,
        instruction: PostText,
    },
    UpdateTiming {
        by: ScheduleActor,
        timing: workspace_model::automation_timing::TimingRule,
        ends_at: crate::ScheduleEnd,
    },
    /// Changes the timeout of runs recorded from now on.
    UpdateTimeout {
        by: ScheduleActor,
        timeout: RunTimeoutSeconds,
    },
}

impl EventTag for ScheduleEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Due { .. } => "due",
            Self::Disable { .. } => "disable",
            Self::Enable { .. } => "enable",
            Self::UpdateInstruction { .. } => "update_instruction",
            Self::UpdateTiming { .. } => "update_timing",
            Self::UpdateTimeout { .. } => "update_timeout",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScheduleEffect {
    /// Record this run, due at its mark, with the instruction and timeout frozen onto it.
    RecordRun(ScheduleRunRecord),
    /// Record this firing as a missed run; nothing is sent to the Mac.
    RecordMissedRun(ScheduleRunRecord),
    ScheduleAt(EngineTime),
    ClearSchedule,
}

type Step = Result<(ScheduleRecord, Vec<ScheduleEffect>), TransitionError<ScheduleRefusal>>;

fn domain(refusal: ScheduleRefusal) -> TransitionError<ScheduleRefusal> {
    TransitionError::Domain(refusal)
}

impl Machine for ScheduleMachine {
    const KIND: MachineKind = MachineKind("s4b_schedule");
    type State = ScheduleRecord;
    type Event = ScheduleEvent;
    type Effect = ScheduleEffect;
    type Error = ScheduleRefusal;

    fn transition(
        schedule: &ScheduleRecord,
        event: ScheduleEvent,
        context: &mut Context<'_>,
    ) -> Step {
        // CO3: a finished schedule takes no event, so nothing fires late.
        if schedule.is_terminal() {
            return Err(TransitionError::NotAllowed {
                state: schedule.state_tag(),
                event: event.event_tag(),
            });
        }
        let now = context.now;
        let (mut next, effects) = match event {
            ScheduleEvent::Due {
                occurrence,
                previous_run,
            } => due(schedule, occurrence, previous_run, context)?,
            ScheduleEvent::Disable { by } => {
                can_mutate_schedule(&by, schedule).map_err(domain)?;
                disable(schedule)
            }
            ScheduleEvent::Enable { by } => {
                can_mutate_schedule(&by, schedule).map_err(domain)?;
                enable(schedule, now)?
            }
            ScheduleEvent::UpdateInstruction { by, instruction } => {
                can_mutate_schedule(&by, schedule).map_err(domain)?;
                let mut next = schedule.clone();
                next.instruction = instruction;
                (next, vec![])
            }
            ScheduleEvent::UpdateTiming {
                by,
                timing,
                ends_at,
            } => {
                can_mutate_schedule(&by, schedule).map_err(domain)?;
                let (anchor_at, first) =
                    crate::s4b_schedule_rules::admit_timing(&timing, ends_at, now)
                        .map_err(domain)?;
                let mut next = schedule.clone();
                next.anchor_at = anchor_at;
                next.timing = timing;
                next.ends_at = ends_at;
                if next.state == ScheduleLifecycleState::Disabled {
                    (next, vec![])
                } else {
                    let boundary = next.evaluated_through_at.map_or(now, |mark| mark.max(now));
                    // Interval admission can return the anchor itself, including the edit mark.
                    next.next_due_at = if first > boundary {
                        Some(first)
                    } else {
                        occurrence_after(&next, boundary).map_err(domain)?
                    };
                    match next.next_due_at {
                        Some(due) => (next, vec![ScheduleEffect::ScheduleAt(due)]),
                        None => (finished(&next), vec![ScheduleEffect::ClearSchedule]),
                    }
                }
            }
            ScheduleEvent::UpdateTimeout { by, timeout } => {
                can_mutate_schedule(&by, schedule).map_err(domain)?;
                let mut next = schedule.clone();
                next.run_timeout = timeout;
                (next, vec![])
            }
        };
        if next != *schedule {
            next.updated_at = now.max(schedule.updated_at);
        }
        next.check().map_err(domain)?;
        Ok((next, effects))
    }

    fn transitions() -> &'static [Transition] {
        TRANSITIONS
    }

    fn next_due(schedule: &ScheduleRecord) -> Option<EngineTime> {
        match schedule.state {
            ScheduleLifecycleState::Active => schedule.next_due_at,
            ScheduleLifecycleState::Disabled | ScheduleLifecycleState::Finished => None,
        }
    }
}

fn due(
    schedule: &ScheduleRecord,
    occurrence: EngineTime,
    previous_run: PreviousRun,
    context: &mut Context<'_>,
) -> Result<(ScheduleRecord, Vec<ScheduleEffect>), TransitionError<ScheduleRefusal>> {
    let now = context.now;
    match schedule.state {
        ScheduleLifecycleState::Active => {}
        // A disabled schedule's alarm was cleared; a late one fires nothing.
        ScheduleLifecycleState::Disabled | ScheduleLifecycleState::Finished => {
            return Err(TransitionError::Stale);
        }
    }
    if schedule.next_due_at != Some(occurrence) || now < occurrence {
        return Err(TransitionError::Stale);
    }
    // CO3: nothing fires after the end. That covers an occurrence after it, and an occurrence
    // before it handled too late after downtime. The final mark can still be taken up
    // within the Engine's usual grace period.
    let missed_end = match schedule.ends_at {
        crate::ScheduleEnd::None {} => false,
        crate::ScheduleEnd::At { at } => {
            now.signed_duration_since(at) > crate::s4b_run_model::RETRY_TAKEUP_GRACE
        }
    };
    if !schedule.ends_at.allows(occurrence) || missed_end {
        let mut next = finished(schedule);
        next.evaluated_through_at = Some(occurrence.max(now));
        return Ok((next, vec![ScheduleEffect::ClearSchedule]));
    }
    let run_id = mint(context.ids).map_err(domain)?;
    let run = match previous_run {
        PreviousRun::Ended => ScheduleEffect::RecordRun(ScheduleRunRecord::recorded(
            run_id,
            schedule,
            occurrence,
            ScheduleRunState::Due {},
            now,
        )),
        // One run at a time: this firing is missed, and the schedule still moves on.
        PreviousRun::NotEnded => ScheduleEffect::RecordMissedRun(ScheduleRunRecord::recorded(
            run_id,
            schedule,
            occurrence,
            ScheduleRunState::Missed {
                missed_at: now,
                reason: MissedReason::PreviousRunStillRunning,
            },
            now,
        )),
    };
    // Every mark that passed during downtime collapses into this one firing; the next due
    // time is strictly after now.
    let through = occurrence.max(now);
    let next_due = occurrence_after(schedule, through).map_err(domain)?;
    let (mut next, alarm) = match next_due {
        Some(due) => {
            let mut next = schedule.clone();
            next.next_due_at = Some(due);
            (next, ScheduleEffect::ScheduleAt(due))
        }
        None => (finished(schedule), ScheduleEffect::ClearSchedule),
    };
    next.evaluated_through_at = Some(through);
    Ok((next, vec![run, alarm]))
}

/// Disabling clears the alarm. Runs already recorded carry on, and an own thread stays owned.
fn disable(schedule: &ScheduleRecord) -> (ScheduleRecord, Vec<ScheduleEffect>) {
    match schedule.state {
        ScheduleLifecycleState::Active => {
            let mut next = schedule.clone();
            next.state = ScheduleLifecycleState::Disabled;
            next.next_due_at = None;
            (next, vec![ScheduleEffect::ClearSchedule])
        }
        ScheduleLifecycleState::Disabled | ScheduleLifecycleState::Finished => {
            (schedule.clone(), vec![])
        }
    }
}

/// Enabling picks the first occurrence strictly after now: marks that passed while disabled
/// are skipped, never caught up. A schedule with no occurrence left within its end finishes.
fn enable(
    schedule: &ScheduleRecord,
    now: EngineTime,
) -> Result<(ScheduleRecord, Vec<ScheduleEffect>), TransitionError<ScheduleRefusal>> {
    match schedule.state {
        ScheduleLifecycleState::Disabled => {}
        ScheduleLifecycleState::Active | ScheduleLifecycleState::Finished => {
            return Ok((schedule.clone(), vec![]));
        }
    }
    let skipped_through = schedule
        .evaluated_through_at
        .map_or(now, |evaluated| evaluated.max(now));
    let (mut next, alarm) = match occurrence_after(schedule, skipped_through).map_err(domain)? {
        Some(due) => {
            let mut next = schedule.clone();
            next.state = ScheduleLifecycleState::Active;
            next.next_due_at = Some(due);
            (next, ScheduleEffect::ScheduleAt(due))
        }
        None => (finished(schedule), ScheduleEffect::ClearSchedule),
    };
    next.evaluated_through_at = Some(skipped_through);
    Ok((next, vec![alarm]))
}

fn finished(schedule: &ScheduleRecord) -> ScheduleRecord {
    let mut next = schedule.clone();
    next.state = ScheduleLifecycleState::Finished;
    next.next_due_at = None;
    next
}

macro_rules! edges {
    ($($from:literal $event:literal $to:literal $terminal:literal;)+) => {
        &[$(Transition { from: $from, event: $event, to: $to, terminal: $terminal }),+]
    };
}

const TRANSITIONS: &[Transition] = edges! {
    "active" "due" "active" false;
    "active" "due" "finished" true;
    "active" "disable" "disabled" false;
    "disabled" "disable" "disabled" false;
    "disabled" "enable" "active" false;
    "disabled" "enable" "finished" true;
    "active" "enable" "active" false;
    "active" "update_instruction" "active" false;
    "disabled" "update_instruction" "disabled" false;
    "active" "update_timing" "active" false;
    "active" "update_timing" "finished" true;
    "disabled" "update_timing" "disabled" false;
    "active" "update_timeout" "active" false;
    "disabled" "update_timeout" "disabled" false;
};

#[cfg(test)]
#[path = "s4b_schedule_machine_test.rs"]
mod tests;

#[cfg(test)]
#[path = "s4b_schedule_machine_property_test.rs"]
mod property_tests;
