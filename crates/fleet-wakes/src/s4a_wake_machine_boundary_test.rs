//! The wake machine at its exact boundaries: a late alarm landing exactly on a later mark
//! covers that mark too (R6), and a lifecycle command at or after the end finishes the wake on
//! its time limit exactly as the end-time alarm would have (R7, CO2).
use super::*;
use crate::s4a_test_fixtures::{SequenceIds, as_session, at, context, owner, repeating};
use central_engine_test_support::checked_step;
use hegel::generators as gs;

fn step(wake: &TrackedWake, event: WakeEvent, now: &str) -> Step {
    WakeMachine::transition(wake, event, &mut context(at(now), &mut SequenceIds(0x900)))
}

fn due(minute: &str) -> WakeEvent {
    WakeEvent::DueReached {
        occurrence: at(&format!("2026-12-02T{minute}:00Z")),
    }
}

fn created(effects: &[WakeEffect]) -> usize {
    effects
        .iter()
        .filter(|effect| match effect {
            WakeEffect::CreateDelivery(_) => true,
            WakeEffect::StopDelivery { .. }
            | WakeEffect::NotifyWaiters(_)
            | WakeEffect::Report(_) => false,
        })
        .count()
}

fn time_limit_state() -> WakeState {
    WakeState::Finished {
        reason: FinishReason::TimeLimit,
    }
}

#[test]
fn r6_a_late_alarm_exactly_on_a_later_mark_covers_that_mark_and_leaves_it_not_due() {
    // Every five minutes from 10:05 until 10:30; the 10:05 alarm runs at exactly 10:15.
    let (wake, effects) = step(
        &repeating("creator"),
        due("10:05"),
        "2026-12-02T10:15:00.000Z",
    )
    .unwrap();
    assert_eq!(
        created(&effects),
        1,
        "one delivery for the whole catch-up window"
    );
    let link = wake.delivery.as_ref().unwrap();
    assert_eq!(link.covered_through_at, at("2026-12-02T10:15:00Z"));
    assert_eq!(wake.next_due_at, Some(at("2026-12-02T10:20:00Z")));
    // Even once that delivery has settled, the 10:15 tick is never due again.
    let (settled, _) = step(
        &wake,
        WakeEvent::DeliveryChanged {
            delivery_id: link.delivery_id.clone(),
            view: DeliveryView::Accepted,
        },
        "2026-12-02T10:15:00Z",
    )
    .unwrap();
    assert_eq!(
        step(&settled, due("10:15"), "2026-12-02T10:15:00Z"),
        Err(TransitionError::Stale)
    );
    let (later, effects) = step(&settled, due("10:20"), "2026-12-02T10:20:00Z").unwrap();
    assert_eq!(created(&effects), 1);
    assert_eq!(
        later.delivery.as_ref().unwrap().covered_through_at,
        at("2026-12-02T10:20:00Z")
    );
}

/// The four lifecycle commands, each by the owner.
fn commands() -> [WakeEvent; 4] {
    [
        WakeEvent::Pause { by: owner() },
        WakeEvent::Resume { by: owner() },
        WakeEvent::Cancel { by: owner() },
        WakeEvent::Replace {
            by: owner(),
            replacement: "01890f2e-7b4c-7cc0-98c4-0000000000e1".parse().unwrap(),
        },
    ]
}

/// An active and a paused wake, each once before its first fire and once with an undispatched
/// delivery.
fn holders() -> Vec<TrackedWake> {
    let (fired, _) = step(&repeating("creator"), due("10:05"), "2026-12-02T10:05:00Z").unwrap();
    let mut wakes = Vec::new();
    for wake in [repeating("creator"), fired] {
        let mut paused = wake.clone();
        paused.state = WakeState::Paused;
        wakes.push(wake);
        wakes.push(paused);
    }
    wakes
}

#[test]
fn r7_every_lifecycle_command_at_or_after_the_end_finishes_on_the_time_limit_like_the_alarm() {
    for now in ["2026-12-02T10:30:00Z", "2026-12-02T10:41:00Z"] {
        for wake in holders() {
            let (by_alarm, alarm_effects) = step(&wake, WakeEvent::EndTimeReached, now).unwrap();
            assert_eq!(by_alarm.state, time_limit_state());
            for command in commands() {
                let (by_command, effects) = step(&wake, command.clone(), now).unwrap();
                assert_eq!(by_command, by_alarm, "{command:?} on {:?}", wake.state);
                let (report, effects) = effects.split_last().unwrap();
                assert_eq!(effects, alarm_effects.as_slice(), "{command:?}");
                let WakeEffect::Report(report) = report else {
                    panic!("{command:?} reports what happened");
                };
                assert_eq!(report.state, time_limit_state());
                assert!(!by_command.state.holds_slot(), "the expired slot is freed");
            }
        }
    }
}

#[test]
fn r7_before_the_end_commands_keep_their_meaning_and_a_stranger_is_still_refused() {
    let wake = repeating("creator");
    let (cancelled, _) = step(
        &wake,
        WakeEvent::Cancel { by: owner() },
        "2026-12-02T10:29:59Z",
    )
    .unwrap();
    assert_eq!(cancelled.state, WakeState::Cancelled);
    assert_eq!(
        step(
            &wake,
            WakeEvent::Cancel {
                by: as_session("other")
            },
            "2026-12-02T10:30:00Z"
        ),
        Err(TransitionError::Domain(WakeRefusal::NotAuthorized)),
        "the end does not let anyone else manage the wake"
    );
}

#[hegel::test]
fn command_first_and_alarm_first_at_or_after_the_end_reach_the_same_state(case: hegel::TestCase) {
    let wakes = holders();
    let wake = &wakes[case.draw(gs::integers::<usize>().max_value(wakes.len() - 1))];
    let seconds = case.draw(gs::integers::<i64>().min_value(0).max_value(3_600));
    let now = wake.definition.expires_at + chrono::Duration::seconds(seconds);
    let command = commands()[case.draw(gs::integers::<usize>().max_value(3))].clone();
    let run = |state: &TrackedWake, event: WakeEvent, step| {
        checked_step::<WakeMachine>(state, event, now, step)
    };

    // Command first, then the alarm that was already due.
    let (command_first, _) = run(wake, command.clone(), 1).unwrap();
    let alarm_after = run(&command_first, WakeEvent::EndTimeReached, 2);
    // Alarm first, then the command.
    let (alarm_first, _) = run(wake, WakeEvent::EndTimeReached, 3).unwrap();
    let command_after = run(&alarm_first, command.clone(), 4);

    assert_eq!(command_first, alarm_first);
    assert_eq!(alarm_after, Err(TransitionError::Stale));
    assert_eq!(alarm_first.state, time_limit_state());
    // A late command never revives or rewrites the end: each command meets the finished wake
    // with exactly its own terminal answer.
    let finished = alarm_first.state;
    match (&command, command_after) {
        (WakeEvent::Pause { .. }, after) => assert_eq!(
            after,
            Err(TransitionError::Domain(WakeRefusal::InvalidState {
                current: finished,
                required: WakeState::Active,
            }))
        ),
        (WakeEvent::Resume { .. }, after) => assert_eq!(
            after,
            Err(TransitionError::Domain(WakeRefusal::InvalidState {
                current: finished,
                required: WakeState::Paused,
            }))
        ),
        (WakeEvent::Replace { .. }, after) => assert_eq!(after, Err(TransitionError::Stale)),
        (WakeEvent::Cancel { .. }, Ok((settled, effects))) => {
            assert_eq!(settled, alarm_first);
            let [WakeEffect::Report(report)] = effects.as_slice() else {
                panic!("a late cancel only reports the finished wake: {effects:?}");
            };
            assert_eq!(report.state, time_limit_state());
        }
        (WakeEvent::Cancel { .. }, Err(error)) => {
            panic!("a late cancel answers with the finished wake, not {error:?}")
        }
        (other, _) => panic!("commands() drew a non-command event {other:?}"),
    }
}
