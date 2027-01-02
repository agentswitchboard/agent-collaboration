//! Hegel properties over arbitrary schedule event sequences: nothing fires after a disable or
//! the end (CO3), disabled marks are never caught up, downtime collapses into one run, the
//! evaluated time only moves forward and stays before the next due time, and every run id is
//! a UUIDv7.
use super::*;
use crate::s4b_run_model::{MissedReason, ScheduleRunState, StartAttempt};
use crate::s4b_schedule_model::ScheduleEnd;
use crate::s4b_test_fixtures::{
    admitted, as_session, at, every, five_minutely, instruction, owner,
};
use central_engine_test_support::{checked_step, reach::ReachTracker};
use chrono::Duration;
use hegel::generators as gs;
use workspace_model::automation_timing::TimingRule;

const START: &str = "2026-12-02T10:00:00Z";

fn actor(index: u8) -> ScheduleActor {
    match index {
        0 => as_session("creator"),
        1 => as_session("target"),
        2 => owner(),
        _ => as_session("other"),
    }
}

fn schedule_fixtures() -> [ScheduleRecord; 5] {
    [
        every(300),
        every(900),
        TimingRule::Cron {
            expression: "*/10 * * * *".to_owned(),
            timezone: "America/New_York".to_owned(),
        },
        TimingRule::After { seconds: 1_800 },
        TimingRule::At {
            at: at(START) + Duration::minutes(20),
        },
    ]
    .map(|timing| admitted(timing, ScheduleEnd::None {}, START))
}

fn drawn_schedule(case: &hegel::TestCase, fixtures: &[ScheduleRecord; 5]) -> ScheduleRecord {
    let index = case.draw(gs::integers::<usize>().max_value(fixtures.len() - 1));
    let mut schedule = fixtures[index].clone();
    // All drawn ends are on the grid and at or after the latest first mark (10:30).
    schedule.ends_at = if case.draw(gs::booleans()) {
        ScheduleEnd::None {}
    } else {
        ScheduleEnd::At {
            at: at(START)
                + Duration::minutes(
                    5 * case.draw(gs::integers::<i64>().min_value(6).max_value(24)),
                ),
        }
    };
    schedule
}

#[test]
fn a_disabled_mark_is_skipped_and_a_live_prior_run_records_a_miss() {
    let first = at(START);
    let disabled_mark = first + Duration::minutes(5);
    let reenabled_at = first + Duration::minutes(6);
    let next_mark = first + Duration::minutes(10);
    let following_mark = first + Duration::minutes(15);
    let due = |occurrence, previous_run| ScheduleEvent::Due {
        occurrence,
        previous_run,
    };

    let initial = five_minutely();
    let (fired, effects) =
        checked_step::<ScheduleMachine>(&initial, due(first, PreviousRun::Ended), first, 0)
            .unwrap();
    let [
        ScheduleEffect::RecordRun(first_run),
        ScheduleEffect::ScheduleAt(alarm),
    ] = effects.as_slice()
    else {
        panic!("first mark must record one due run and arm the next mark: {effects:?}");
    };
    assert_eq!(*alarm, disabled_mark);
    assert_eq!(first_run.due_at, first);
    assert_eq!(first_run.state, ScheduleRunState::Due {});
    assert_eq!(first_run.instruction_text, initial.instruction);
    assert_eq!(first_run.effective_timeout, initial.run_timeout);

    let (disabled, effects) =
        checked_step::<ScheduleMachine>(&fired, ScheduleEvent::Disable { by: owner() }, first, 8)
            .unwrap();
    assert_eq!(disabled.state, ScheduleLifecycleState::Disabled);
    assert_eq!(disabled.next_due_at, None);
    assert_eq!(effects, [ScheduleEffect::ClearSchedule]);
    assert_eq!(
        checked_step::<ScheduleMachine>(
            &disabled,
            due(disabled_mark, PreviousRun::Ended),
            disabled_mark,
            16,
        ),
        Err(TransitionError::Stale),
    );

    let (reenabled, effects) = checked_step::<ScheduleMachine>(
        &disabled,
        ScheduleEvent::Enable { by: owner() },
        reenabled_at,
        24,
    )
    .unwrap();
    assert_eq!(reenabled.state, ScheduleLifecycleState::Active);
    assert_eq!(reenabled.next_due_at, Some(next_mark));
    assert_eq!(reenabled.evaluated_through_at, Some(reenabled_at));
    assert_eq!(effects, [ScheduleEffect::ScheduleAt(next_mark)]);
    let (schedule, effects) = checked_step::<ScheduleMachine>(
        &reenabled,
        due(next_mark, PreviousRun::NotEnded),
        next_mark,
        32,
    )
    .unwrap();
    let [
        ScheduleEffect::RecordMissedRun(missed),
        ScheduleEffect::ScheduleAt(alarm),
    ] = effects.as_slice()
    else {
        panic!("an active previous run must leave one missed run and the next alarm: {effects:?}");
    };
    assert_eq!(missed.due_at, next_mark);
    assert_eq!(
        missed.state,
        ScheduleRunState::Missed {
            missed_at: next_mark,
            reason: MissedReason::PreviousRunStillRunning,
        }
    );
    assert_eq!(*alarm, following_mark);
    assert_eq!(schedule.next_due_at, Some(following_mark));
    assert_ne!(first_run.run_id, missed.run_id);
}

#[test]
fn schedule_sequences_keep_every_s4b_invariant() {
    let mut reach = ReachTracker::new(&[
        "run recorded",
        "disabled",
        "disabled mark refused",
        "reenabled",
        "previous run still active",
        "finished",
        "stranger refused",
        "stale mark refused",
        "finished schedule refused",
        "instruction updated",
        "timeout updated",
    ]);
    let fixtures = schedule_fixtures();
    hegel::Hegel::new(|case| schedule_history(&case, &fixtures, &mut reach)).run();
    reach.assert_all_reached();
}

struct ScheduleHistory {
    schedule: ScheduleRecord,
    alarm: Option<EngineTime>,
    now: EngineTime,
    fired: Vec<EngineTime>,
}

fn schedule_history(
    case: &hegel::TestCase,
    fixtures: &[ScheduleRecord; 5],
    reach: &mut ReachTracker,
) {
    let schedule = drawn_schedule(case, fixtures);
    // Admission seeds the first arm. Every later arm comes from the effects under test.
    let mut world = ScheduleHistory {
        alarm: schedule.next_due_at,
        schedule,
        now: at(START),
        fired: Vec::new(),
    };
    for step in 1..=case.draw(gs::integers::<u64>().min_value(1).max_value(60)) {
        world.now +=
            Duration::seconds(case.draw(gs::integers::<i64>().min_value(0).max_value(900)));
        let actor_index = case.draw(gs::integers::<u8>().max_value(3));
        let previous_run = if case.draw(gs::booleans()) {
            PreviousRun::Ended
        } else {
            PreviousRun::NotEnded
        };
        let event = match case.draw(gs::integers::<u8>().max_value(7)) {
            0..=2 => ScheduleEvent::Due {
                occurrence: world.alarm.unwrap_or(world.now),
                previous_run,
            },
            3 => ScheduleEvent::Due {
                occurrence: at(START)
                    + Duration::minutes(
                        case.draw(gs::integers::<i64>().min_value(0).max_value(150)),
                    ),
                previous_run,
            },
            4 => ScheduleEvent::Disable {
                by: actor(actor_index),
            },
            5 => ScheduleEvent::Enable {
                by: actor(actor_index),
            },
            6 => ScheduleEvent::UpdateInstruction {
                by: actor(actor_index),
                instruction: instruction(if case.draw(gs::booleans()) {
                    "filter the results"
                } else {
                    "an edited instruction"
                }),
            },
            _ => ScheduleEvent::UpdateTimeout {
                by: actor(actor_index),
                timeout: RunTimeoutSeconds::try_from(
                    case.draw(gs::integers::<u32>().min_value(1).max_value(7_200)),
                )
                .unwrap(),
            },
        };
        world.apply(event, step, reach);
    }
}

impl ScheduleHistory {
    fn apply(&mut self, event: ScheduleEvent, step: u64, reach: &mut ReachTracker) {
        let before = &self.schedule;
        let now = self.now;
        let actual = checked_step::<ScheduleMachine>(before, event.clone(), now, step * 8);
        if let Some((refusal, label)) = self.expected_refusal(&event) {
            assert_eq!(actual, Err(refusal), "{event:?}");
            reach.mark(label);
            return;
        }
        let (next, effects) = actual.unwrap();
        let mut expected = before.clone();
        let mut record = None;
        let mut alarm_effect = None;
        let label = match event.clone() {
            ScheduleEvent::Due {
                occurrence,
                previous_run,
            } => {
                let within_end = match before.ends_at {
                    ScheduleEnd::None {} => true,
                    ScheduleEnd::At { at } => occurrence <= at && now <= at + Duration::seconds(50),
                };
                expected.evaluated_through_at = Some(now);
                let next_mark = if within_end {
                    record = Some((occurrence, previous_run));
                    following_mark(before, now)
                } else {
                    None
                };
                alarm_effect = Some(set_expected_alarm(&mut expected, next_mark));
                None
            }
            ScheduleEvent::Disable { .. } if before.state == ScheduleLifecycleState::Active => {
                expected.state = ScheduleLifecycleState::Disabled;
                expected.next_due_at = None;
                alarm_effect = Some(ScheduleEffect::ClearSchedule);
                Some("disabled")
            }
            ScheduleEvent::Enable { .. } if before.state == ScheduleLifecycleState::Disabled => {
                let through = before
                    .evaluated_through_at
                    .map_or(now, |last| last.max(now));
                expected.evaluated_through_at = Some(through);
                alarm_effect = Some(set_expected_alarm(
                    &mut expected,
                    following_mark(before, through),
                ));
                (expected.state == ScheduleLifecycleState::Active).then_some("reenabled")
            }
            ScheduleEvent::UpdateInstruction { instruction, .. } => {
                expected.instruction = instruction;
                Some("instruction updated")
            }
            ScheduleEvent::UpdateTimeout { timeout, .. } => {
                expected.run_timeout = timeout;
                Some("timeout updated")
            }
            ScheduleEvent::UpdateTiming { .. }
            | ScheduleEvent::Disable { .. }
            | ScheduleEvent::Enable { .. } => None,
        };
        if expected != *before {
            expected.updated_at = now;
        }
        assert_eq!(next, expected, "{event:?}");
        let (reported_run, alarm_effects) = if let Some((occurrence, previous_run)) = record {
            let (recorded, remaining) = effects.split_first().expect("a firing must emit its run");
            let label = self.assert_run(recorded, occurrence, previous_run);
            (Some((occurrence, label)), remaining)
        } else {
            (None, effects.as_slice())
        };
        assert_eq!(alarm_effects, alarm_effect.as_slice(), "{event:?}");
        let alarm = match alarm_effects {
            [ScheduleEffect::ScheduleAt(at)] => Some(*at),
            [ScheduleEffect::ClearSchedule] => None,
            [] => self.alarm,
            _ => panic!("wrong alarm effect for {event:?}: {alarm_effects:?}"),
        };
        if let Some((occurrence, label)) = reported_run {
            self.fired.push(occurrence);
            reach.mark(label);
        }
        if let Some(label) = label {
            reach.mark(label);
        }
        if next.state == ScheduleLifecycleState::Finished {
            reach.mark("finished");
        }
        self.alarm = alarm;
        self.schedule = next;
    }

    fn expected_refusal(
        &self,
        event: &ScheduleEvent,
    ) -> Option<(TransitionError<ScheduleRefusal>, &'static str)> {
        if self.schedule.state == ScheduleLifecycleState::Finished {
            return Some((
                TransitionError::NotAllowed {
                    state: "finished",
                    event: event.event_tag(),
                },
                "finished schedule refused",
            ));
        }
        match event {
            ScheduleEvent::Due { .. }
                if self.schedule.state == ScheduleLifecycleState::Disabled =>
            {
                Some((TransitionError::Stale, "disabled mark refused"))
            }
            ScheduleEvent::Due { occurrence, .. }
                if self.alarm != Some(*occurrence) || self.now < *occurrence =>
            {
                Some((TransitionError::Stale, "stale mark refused"))
            }
            ScheduleEvent::Disable { by }
            | ScheduleEvent::Enable { by }
            | ScheduleEvent::UpdateInstruction { by, .. }
            | ScheduleEvent::UpdateTiming { by, .. }
            | ScheduleEvent::UpdateTimeout { by, .. }
                if *by == as_session("other") =>
            {
                Some((
                    TransitionError::Domain(ScheduleRefusal::NotAuthorized {}),
                    "stranger refused",
                ))
            }
            ScheduleEvent::Due { .. }
            | ScheduleEvent::Disable { .. }
            | ScheduleEvent::Enable { .. }
            | ScheduleEvent::UpdateInstruction { .. }
            | ScheduleEvent::UpdateTiming { .. }
            | ScheduleEvent::UpdateTimeout { .. } => None,
        }
    }

    fn assert_run(
        &self,
        effect: &ScheduleEffect,
        occurrence: EngineTime,
        previous_run: PreviousRun,
    ) -> &'static str {
        let (run, state, label) = match (effect, previous_run) {
            (ScheduleEffect::RecordRun(run), PreviousRun::Ended) => {
                (run, ScheduleRunState::Due {}, "run recorded")
            }
            (ScheduleEffect::RecordMissedRun(run), PreviousRun::NotEnded) => (
                run,
                ScheduleRunState::Missed {
                    missed_at: self.now,
                    reason: MissedReason::PreviousRunStillRunning,
                },
                "previous run still active",
            ),
            _ => panic!("wrong run effect for {previous_run:?}: {effect:?}"),
        };
        assert_eq!(
            uuid::Uuid::parse_str(run.run_id.as_str())
                .unwrap()
                .get_version_num(),
            7
        );
        assert!(
            self.fired.last().is_none_or(|last| *last < occurrence),
            "a mark must fire once, in order"
        );
        assert_eq!(
            *run,
            ScheduleRunRecord {
                run_session_id: None,
                run_summary: None,
                run_id: run.run_id.clone(),
                schedule_id: self.schedule.schedule_id.clone(),
                target: self.schedule.target.clone(),
                instruction_text: self.schedule.instruction.clone(),
                effective_timeout: self.schedule.run_timeout,
                due_at: occurrence,
                retry_count: StartAttempt::AT_MARK,
                state,
                created_at: self.now,
                updated_at: self.now,
            }
        );
        label
    }
}

fn set_expected_alarm(schedule: &mut ScheduleRecord, at: Option<EngineTime>) -> ScheduleEffect {
    schedule.next_due_at = at;
    schedule.state = if at.is_some() {
        ScheduleLifecycleState::Active
    } else {
        ScheduleLifecycleState::Finished
    };
    at.map_or(ScheduleEffect::ClearSchedule, ScheduleEffect::ScheduleAt)
}

// The generated cron is every ten minutes during this December window, where New York's UTC
// offset is a whole number of hours. Interval and one-shot expectations use the fixture anchor.
fn following_mark(schedule: &ScheduleRecord, through: EngineTime) -> Option<EngineTime> {
    let anchor = schedule.anchor_at;
    let after_interval = |seconds: i64| {
        let elapsed = (through - anchor).num_seconds();
        anchor + Duration::seconds((elapsed.div_euclid(seconds) + 1) * seconds)
    };
    let next = match schedule.timing {
        TimingRule::Interval { seconds } => after_interval(i64::from(seconds)),
        TimingRule::Cron { .. } => after_interval(600),
        TimingRule::After { seconds } => anchor + Duration::seconds(i64::from(seconds)),
        TimingRule::At { at } => at,
    };
    (next > through
        && match schedule.ends_at {
            ScheduleEnd::None {} => true,
            ScheduleEnd::At { at } => next <= at,
        })
    .then_some(next)
}
