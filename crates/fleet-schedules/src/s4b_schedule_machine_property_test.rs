//! Hegel properties over arbitrary schedule event sequences: nothing fires after a disable or
//! the end (CO3), disabled marks are never caught up, downtime collapses into one run, the
//! evaluated time only moves forward and stays before the next due time, and every run id is
//! a UUIDv7.
use super::*;
use crate::s4b_run_model::{MissedReason, ScheduleRunState};
use crate::s4b_schedule_model::ScheduleEnd;
use crate::s4b_test_fixtures::{
    admitted, as_session, at, every, five_minutely, instruction, owner, until,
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

fn drawn_schedule(case: &hegel::TestCase) -> ScheduleRecord {
    let timing = match case.draw(gs::integers::<u8>().max_value(3)) {
        0 => every(300),
        1 => every(900),
        2 => TimingRule::Cron {
            expression: "*/10 * * * *".to_owned(),
            timezone: "America/New_York".to_owned(),
        },
        _ => TimingRule::After { seconds: 1_800 },
    };
    let ends_at = if case.draw(gs::booleans()) {
        ScheduleEnd::None {}
    } else {
        until("2026-12-02T12:00:00Z")
    };
    admitted(timing, ends_at, START)
}

/// One schedule and the clock, advanced only through the machine, with what it recorded.
struct World {
    schedule: ScheduleRecord,
    now: EngineTime,
    step: u64,
    /// Every occurrence that produced a run, in order.
    fired: Vec<EngineTime>,
}

impl World {
    fn apply(&mut self, event: ScheduleEvent) {
        self.step += 1;
        let before = self.schedule.clone();
        let enabling = matches!(event, ScheduleEvent::Enable { .. })
            && before.state == ScheduleLifecycleState::Disabled;
        let (next, effects) =
            match checked_step::<ScheduleMachine>(&before, event, self.now, self.step * 8) {
                Ok(moved) => moved,
                Err(refusal) => {
                    if before.is_terminal() {
                        assert!(
                            matches!(refusal, TransitionError::NotAllowed { .. }),
                            "CO3: a finished schedule takes no event: {refusal:?}"
                        );
                    }
                    return;
                }
            };
        assert!(
            !before.is_terminal(),
            "CO3: a finished schedule never moves"
        );
        let runs: Vec<&ScheduleRunRecord> = effects
            .iter()
            .filter_map(|effect| match effect {
                ScheduleEffect::RecordRun(run) | ScheduleEffect::RecordMissedRun(run) => Some(run),
                ScheduleEffect::ScheduleAt(_) | ScheduleEffect::ClearSchedule => None,
            })
            .collect();
        assert!(runs.len() <= 1, "U5: one firing per transition");
        for run in &runs {
            assert_eq!(
                before.state,
                ScheduleLifecycleState::Active,
                "CO3: only active fires"
            );
            assert_eq!(
                Some(run.due_at),
                before.next_due_at,
                "the stored mark fires"
            );
            if let ScheduleEnd::At { at } = before.ends_at {
                assert!(run.due_at <= at, "CO3: no occurrence after the end");
                assert!(
                    self.now <= at + crate::s4b_run_model::RETRY_TAKEUP_GRACE,
                    "CO3: nothing is recorded after the end, even after downtime"
                );
            }
            assert!(run.due_at <= self.now, "never early");
            assert_eq!(run.instruction_text, before.instruction);
            assert_eq!(run.effective_timeout, before.run_timeout);
            assert_eq!(
                uuid::Uuid::parse_str(run.run_id.as_str())
                    .unwrap()
                    .get_version_num(),
                7
            );
            self.fired.push(run.due_at);
        }
        if let (Some(before), Some(after)) =
            (before.evaluated_through_at, next.evaluated_through_at)
        {
            assert!(after >= before, "the evaluated time only moves forward");
        }
        if let (Some(due), Some(evaluated)) = (next.next_due_at, next.evaluated_through_at) {
            assert!(
                due > evaluated,
                "the next due time is after the evaluated time"
            );
        }
        if !runs.is_empty() {
            assert!(
                next.next_due_at.is_none_or(|due| due > self.now),
                "U5: downtime collapses into this firing"
            );
        }
        if enabling && next.state == ScheduleLifecycleState::Active {
            assert!(
                next.next_due_at.is_some_and(|due| due > self.now),
                "U4: no disabled mark is caught up"
            );
        }
        assert_eq!(
            ScheduleMachine::next_due(&next).is_some(),
            next.state == ScheduleLifecycleState::Active,
            "only an active schedule has an alarm"
        );
        assert_eq!(next.schedule_id, before.schedule_id);
        assert_eq!(next.target, before.target);
        assert_eq!(
            next.ownership, before.ownership,
            "disabling never releases a thread"
        );
        self.schedule = next;
    }
}

fn schedule_prefix() -> World {
    let mut reach = ReachTracker::new(&[
        "run recorded",
        "disabled",
        "disabled mark refused",
        "reenabled",
        "previous run still active",
    ]);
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
    reach.mark("run recorded");

    let (disabled, effects) =
        checked_step::<ScheduleMachine>(&fired, ScheduleEvent::Disable { by: owner() }, first, 8)
            .unwrap();
    assert_eq!(disabled.state, ScheduleLifecycleState::Disabled);
    assert_eq!(disabled.next_due_at, None);
    assert_eq!(effects, [ScheduleEffect::ClearSchedule]);
    reach.mark("disabled");
    assert_eq!(
        checked_step::<ScheduleMachine>(
            &disabled,
            due(disabled_mark, PreviousRun::Ended),
            disabled_mark,
            16,
        ),
        Err(TransitionError::Stale),
    );
    reach.mark("disabled mark refused");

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
    reach.mark("reenabled");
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
    reach.mark("previous run still active");
    reach.assert_all_reached();

    World {
        schedule,
        now: next_mark,
        step: 4,
        fired: vec![first, next_mark],
    }
}

#[hegel::test]
fn schedule_sequences_keep_every_s4b_invariant(case: hegel::TestCase) {
    let mut world = schedule_prefix();
    if case.draw(gs::booleans()) {
        // Also explore the original start over intervals, cron, and one-shot timings.
        world = World {
            schedule: drawn_schedule(&case),
            now: at(START),
            step: 0,
            fired: Vec::new(),
        };
    }
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(60)) {
        world.now +=
            Duration::seconds(case.draw(gs::integers::<i64>().min_value(0).max_value(900)));
        match case.draw(gs::integers::<u8>().max_value(7)) {
            0..=2 => {
                if let Some(due) =
                    ScheduleMachine::next_due(&world.schedule).filter(|due| *due <= world.now)
                {
                    let previous_run = if case.draw(gs::booleans()) {
                        PreviousRun::Ended
                    } else {
                        PreviousRun::NotEnded
                    };
                    world.apply(ScheduleEvent::Due {
                        occurrence: due,
                        previous_run,
                    });
                }
            }
            3 => {
                // A stale or replayed alarm for any mark.
                let minute = case.draw(gs::integers::<i64>().min_value(0).max_value(150));
                world.apply(ScheduleEvent::Due {
                    occurrence: at(START) + Duration::minutes(minute),
                    previous_run: PreviousRun::Ended,
                });
            }
            4 => world.apply(ScheduleEvent::Disable {
                by: actor(case.draw(gs::integers::<u8>().max_value(3))),
            }),
            5 => world.apply(ScheduleEvent::Enable {
                by: actor(case.draw(gs::integers::<u8>().max_value(3))),
            }),
            6 => world.apply(ScheduleEvent::UpdateInstruction {
                by: actor(case.draw(gs::integers::<u8>().max_value(3))),
                instruction: instruction("an edited instruction"),
            }),
            _ => world.apply(ScheduleEvent::UpdateTimeout {
                by: actor(case.draw(gs::integers::<u8>().max_value(3))),
                timeout: RunTimeoutSeconds::try_from(
                    case.draw(gs::integers::<u32>().min_value(1).max_value(7_200)),
                )
                .unwrap(),
            }),
        }
    }
    assert!(
        world.fired.windows(2).all(|pair| pair[0] < pair[1]),
        "each mark fires at most once, in order: {:?}",
        world.fired
    );
}
