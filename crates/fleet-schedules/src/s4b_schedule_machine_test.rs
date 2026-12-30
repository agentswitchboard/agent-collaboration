//! A schedule fires once per mark with its frozen instruction, catches up once after downtime,
//! records a missed run while the last one is still going, skips marks passed while disabled,
//! and fires nothing after its end (CO3).
use super::*;
use crate::s4b_schedule_model::ScheduleEnd;
use crate::s4b_test_fixtures::{
    SequenceIds, VersionFourIds, admitted, as_session, at, context, every, five_minutely,
    instruction, owner, until,
};
use central_engine_test_support::checked_step;
use workspace_model::automation_timing::TimingRule;

fn step(schedule: &ScheduleRecord, event: ScheduleEvent, now: &str) -> Step {
    checked_step::<ScheduleMachine>(schedule, event, at(now), 0x400)
}

fn due(occurrence: &str) -> ScheduleEvent {
    ScheduleEvent::Due {
        occurrence: at(occurrence),
        previous_run: PreviousRun::Ended,
    }
}

fn recorded_run(effects: &[ScheduleEffect]) -> &ScheduleRunRecord {
    match effects.first() {
        Some(ScheduleEffect::RecordRun(run) | ScheduleEffect::RecordMissedRun(run)) => run,
        Some(ScheduleEffect::ScheduleAt(_) | ScheduleEffect::ClearSchedule) | None => {
            panic!("no run recorded: {effects:?}")
        }
    }
}

#[test]
fn a_due_mark_records_one_run_with_the_frozen_instruction_and_sets_the_next_mark() {
    // Arrange
    let schedule = five_minutely();

    // Act
    let (next, effects) = step(
        &schedule,
        due("2026-12-02T10:00:00Z"),
        "2026-12-02T10:00:00Z",
    )
    .unwrap();

    // Assert
    let run = recorded_run(&effects);
    assert!(matches!(
        effects.first(),
        Some(ScheduleEffect::RecordRun(_))
    ));
    assert_eq!(run.state, ScheduleRunState::Due {});
    assert_eq!(run.instruction_text, schedule.instruction);
    assert_eq!(run.effective_timeout, schedule.run_timeout);
    assert_eq!(run.due_at, at("2026-12-02T10:00:00Z"));
    assert_eq!(
        effects.get(1),
        Some(&ScheduleEffect::ScheduleAt(at("2026-12-02T10:05:00Z")))
    );
    assert_eq!(next.next_due_at, Some(at("2026-12-02T10:05:00Z")));
    assert_eq!(next.evaluated_through_at, Some(at("2026-12-02T10:00:00Z")));
}

#[test]
fn a_stale_or_early_mark_fires_nothing() {
    // Arrange
    let schedule = five_minutely();

    // Act
    let other_mark = step(
        &schedule,
        due("2026-12-02T10:05:00Z"),
        "2026-12-02T10:05:00Z",
    );
    let early = step(
        &schedule,
        due("2026-12-02T10:00:00Z"),
        "2026-12-02T09:59:00Z",
    );

    // Assert
    assert_eq!(other_mark, Err(TransitionError::Stale));
    assert_eq!(early, Err(TransitionError::Stale));
}

#[test]
fn after_downtime_the_missed_marks_collapse_into_one_run() {
    // Arrange: Central was down from 10:00 to 11:02.
    let schedule = five_minutely();

    // Act
    let (next, effects) = step(
        &schedule,
        due("2026-12-02T10:00:00Z"),
        "2026-12-02T11:02:00Z",
    )
    .unwrap();

    // Assert
    assert_eq!(effects.len(), 2, "one run and one alarm: {effects:?}");
    assert_eq!(recorded_run(&effects).due_at, at("2026-12-02T10:00:00Z"));
    assert_eq!(next.next_due_at, Some(at("2026-12-02T11:05:00Z")));
    assert_eq!(next.evaluated_through_at, Some(at("2026-12-02T11:02:00Z")));
}

#[test]
fn a_mark_while_the_previous_run_is_going_is_recorded_missed_and_the_schedule_moves_on() {
    // Arrange
    let schedule = five_minutely();
    let event = ScheduleEvent::Due {
        occurrence: at("2026-12-02T10:00:00Z"),
        previous_run: PreviousRun::NotEnded,
    };

    // Act
    let (next, effects) = step(&schedule, event, "2026-12-02T10:00:00Z").unwrap();

    // Assert
    assert!(matches!(
        effects.first(),
        Some(ScheduleEffect::RecordMissedRun(_))
    ));
    assert_eq!(
        recorded_run(&effects).state,
        ScheduleRunState::Missed {
            missed_at: at("2026-12-02T10:00:00Z"),
            reason: MissedReason::PreviousRunStillRunning,
        }
    );
    assert_eq!(next.next_due_at, Some(at("2026-12-02T10:05:00Z")));
}

#[test]
fn the_mark_at_the_end_fires_and_finishes_the_schedule_and_nothing_fires_after_it() {
    // Arrange
    let schedule = admitted(
        every(300),
        until("2026-12-02T10:10:00Z"),
        "2026-12-02T10:00:00Z",
    );
    let (at_ten_five, _) = step(
        &schedule,
        due("2026-12-02T10:00:00Z"),
        "2026-12-02T10:00:00Z",
    )
    .unwrap();
    let (at_end, _) = step(
        &at_ten_five,
        due("2026-12-02T10:05:00Z"),
        "2026-12-02T10:05:00Z",
    )
    .unwrap();

    // Act
    let (finished, effects) =
        step(&at_end, due("2026-12-02T10:10:00Z"), "2026-12-02T10:10:00Z").unwrap();
    let late = step(
        &finished,
        due("2026-12-02T10:15:00Z"),
        "2026-12-02T10:15:00Z",
    );
    let enable = step(
        &finished,
        ScheduleEvent::Enable { by: owner() },
        "2026-12-02T10:20:00Z",
    );

    // Assert
    assert_eq!(recorded_run(&effects).due_at, at("2026-12-02T10:10:00Z"));
    assert_eq!(effects.get(1), Some(&ScheduleEffect::ClearSchedule));
    assert_eq!(finished.state, ScheduleLifecycleState::Finished);
    assert_eq!(finished.next_due_at, None);
    for refused in [late, enable] {
        assert!(matches!(
            refused,
            Err(TransitionError::NotAllowed {
                state: "finished",
                ..
            })
        ));
    }
}

#[test]
fn a_one_shot_fires_once_and_finishes() {
    // Arrange
    let schedule = admitted(
        TimingRule::At {
            at: at("2026-12-02T12:00:00Z"),
        },
        ScheduleEnd::None {},
        "2026-12-02T10:00:00Z",
    );

    // Act
    let (next, effects) = step(
        &schedule,
        due("2026-12-02T12:00:00Z"),
        "2026-12-02T12:00:00Z",
    )
    .unwrap();

    // Assert
    assert_eq!(next.state, ScheduleLifecycleState::Finished);
    assert_eq!(effects.get(1), Some(&ScheduleEffect::ClearSchedule));
}

#[test]
fn disabled_marks_are_skipped_and_enabling_picks_the_first_mark_after_now() {
    // Arrange: the 10:00 mark fired, then the schedule was disabled before 10:05.
    let (fired, _) = step(
        &five_minutely(),
        due("2026-12-02T10:00:00Z"),
        "2026-12-02T10:00:00Z",
    )
    .unwrap();
    let (disabled, cleared) = step(
        &fired,
        ScheduleEvent::Disable {
            by: as_session("target"),
        },
        "2026-12-02T10:01:00Z",
    )
    .unwrap();

    // Act
    let late_alarm = step(
        &disabled,
        due("2026-12-02T10:05:00Z"),
        "2026-12-02T10:05:00Z",
    );
    let (enabled, effects) = step(
        &disabled,
        ScheduleEvent::Enable {
            by: as_session("creator"),
        },
        "2026-12-02T10:20:00Z",
    )
    .unwrap();

    // Assert
    assert_eq!(cleared, vec![ScheduleEffect::ClearSchedule]);
    assert_eq!(disabled.next_due_at, None);
    assert_eq!(late_alarm, Err(TransitionError::Stale));
    assert_eq!(
        effects,
        vec![ScheduleEffect::ScheduleAt(at("2026-12-02T10:25:00Z"))],
        "the 10:05 to 10:20 marks are never caught up"
    );
    assert_eq!(enabled.state, ScheduleLifecycleState::Active);
    assert_eq!(
        enabled.evaluated_through_at,
        Some(at("2026-12-02T10:20:00Z"))
    );
}

#[test]
fn enabling_after_the_end_finishes_the_schedule_without_a_run() {
    // Arrange
    let schedule = admitted(
        every(300),
        until("2026-12-02T10:30:00Z"),
        "2026-12-02T10:00:00Z",
    );
    let (disabled, _) = step(
        &schedule,
        ScheduleEvent::Disable { by: owner() },
        "2026-12-02T10:00:00Z",
    )
    .unwrap();

    // Act
    let (finished, effects) = step(
        &disabled,
        ScheduleEvent::Enable { by: owner() },
        "2026-12-02T10:30:00Z",
    )
    .unwrap();

    // Assert
    assert_eq!(finished.state, ScheduleLifecycleState::Finished);
    assert_eq!(effects, vec![ScheduleEffect::ClearSchedule]);
}

#[test]
fn an_edit_reaches_only_runs_recorded_after_it() {
    // Arrange
    let schedule = five_minutely();
    let (fired, first) = step(
        &schedule,
        due("2026-12-02T10:00:00Z"),
        "2026-12-02T10:00:00Z",
    )
    .unwrap();
    let first_run = recorded_run(&first).clone();

    // Act
    let (edited, _) = step(
        &fired,
        ScheduleEvent::UpdateInstruction {
            by: as_session("creator"),
            instruction: instruction("summarise today's merges"),
        },
        "2026-12-02T10:01:00Z",
    )
    .unwrap();
    let (retimed, _) = step(
        &edited,
        ScheduleEvent::UpdateTimeout {
            by: owner(),
            timeout: RunTimeoutSeconds::try_from(600).unwrap(),
        },
        "2026-12-02T10:02:00Z",
    )
    .unwrap();
    let (_, second) = step(
        &retimed,
        due("2026-12-02T10:05:00Z"),
        "2026-12-02T10:05:00Z",
    )
    .unwrap();

    // Assert
    let second_run = recorded_run(&second);
    assert_eq!(first_run.instruction_text, schedule.instruction);
    assert_eq!(first_run.effective_timeout, RunTimeoutSeconds::DEFAULT);
    assert_eq!(
        second_run.instruction_text.as_str(),
        "summarise today's merges"
    );
    assert_eq!(second_run.effective_timeout.seconds(), 600);
    assert_eq!(retimed.updated_at, at("2026-12-02T10:02:00Z"));
}

#[test]
fn a_stranger_may_not_disable_enable_or_edit() {
    // Arrange
    let schedule = five_minutely();
    let stranger = as_session("other");
    let events = [
        ScheduleEvent::Disable {
            by: stranger.clone(),
        },
        ScheduleEvent::Enable {
            by: stranger.clone(),
        },
        ScheduleEvent::UpdateInstruction {
            by: stranger.clone(),
            instruction: instruction("something else"),
        },
        ScheduleEvent::UpdateTimeout {
            by: stranger,
            timeout: RunTimeoutSeconds::DEFAULT,
        },
    ];

    for event in events {
        // Act
        let refused = step(&schedule, event, "2026-12-02T10:00:00Z");

        // Assert
        assert_eq!(
            refused,
            Err(TransitionError::Domain(ScheduleRefusal::NotAuthorized {}))
        );
    }
}

/// Every five minutes from 09:50, ending at 10:00, with its 09:50 mark fired: next due 09:55.
fn ending_at_ten() -> ScheduleRecord {
    let schedule = admitted(
        every(300),
        until("2026-12-02T10:00:00Z"),
        "2026-12-02T09:50:00Z",
    );
    step(
        &schedule,
        due("2026-12-02T09:50:00Z"),
        "2026-12-02T09:50:00Z",
    )
    .unwrap()
    .0
}

#[test]
fn downtime_past_the_end_finishes_the_schedule_without_a_run() {
    // Arrange: the 09:55 mark is due, and Central is down until 10:30.
    let schedule = ending_at_ten();
    assert_eq!(schedule.next_due_at, Some(at("2026-12-02T09:55:00Z")));

    // Act
    let (finished, effects) = step(
        &schedule,
        due("2026-12-02T09:55:00Z"),
        "2026-12-02T10:30:00Z",
    )
    .unwrap();

    // Assert: CO3, nothing runs after the end.
    assert_eq!(effects, vec![ScheduleEffect::ClearSchedule]);
    assert_eq!(finished.state, ScheduleLifecycleState::Finished);
    assert_eq!(finished.next_due_at, None);
}

#[test]
fn a_mark_handled_exactly_at_the_end_still_fires_and_finishes() {
    // Arrange: the 09:55 mark, handled late at 10:00, the end itself.
    let schedule = ending_at_ten();

    // Act
    let (finished, effects) = step(
        &schedule,
        due("2026-12-02T09:55:00Z"),
        "2026-12-02T10:00:00Z",
    )
    .unwrap();

    // Assert: the end is inclusive; the 10:00 mark collapses into this firing.
    assert_eq!(recorded_run(&effects).due_at, at("2026-12-02T09:55:00Z"));
    assert_eq!(effects.get(1), Some(&ScheduleEffect::ClearSchedule));
    assert_eq!(finished.state, ScheduleLifecycleState::Finished);
}

fn disabled(schedule: &ScheduleRecord) -> ScheduleRecord {
    step(
        schedule,
        ScheduleEvent::Disable { by: owner() },
        "2026-12-02T10:00:00Z",
    )
    .unwrap()
    .0
}

#[test]
fn every_schedule_state_event_pair_matches_the_declared_edges() {
    // Arrange: at 10:00, a schedule that keeps going and one whose 10:00 mark is its last,
    // each active and disabled, and a finished one.
    let ongoing = five_minutely();
    let mut last_mark = ending_at_ten();
    last_mark = step(
        &last_mark,
        due("2026-12-02T09:55:00Z"),
        "2026-12-02T09:55:00Z",
    )
    .unwrap()
    .0;
    let finished = step(
        &last_mark,
        due("2026-12-02T10:00:00Z"),
        "2026-12-02T10:00:00Z",
    )
    .unwrap()
    .0;
    let mut ahead = ongoing.clone();
    ahead.evaluated_through_at = Some(at("2026-12-02T10:05:00Z"));
    ahead.next_due_at = Some(at("2026-12-02T10:10:00Z"));
    ahead.updated_at = at("2026-12-02T10:05:00Z");
    let states = [
        ahead,
        disabled(&ongoing),
        disabled(&last_mark),
        ongoing,
        last_mark,
        finished,
    ];
    let events = [
        ScheduleEvent::UpdateTiming {
            by: owner(),
            timing: every(300),
            ends_at: ScheduleEnd::None {},
        },
        ScheduleEvent::UpdateTiming {
            by: owner(),
            timing: every(300),
            ends_at: until("2026-12-02T10:05:00Z"),
        },
        due("2026-12-02T10:00:00Z"),
        ScheduleEvent::Disable { by: owner() },
        ScheduleEvent::Enable { by: owner() },
        ScheduleEvent::UpdateInstruction {
            by: owner(),
            instruction: instruction("an edited instruction"),
        },
        ScheduleEvent::UpdateTimeout {
            by: owner(),
            timeout: RunTimeoutSeconds::DEFAULT,
        },
    ];
    let cases = states.iter().flat_map(|state| {
        events
            .iter()
            .map(move |event| (state.clone(), event.clone()))
    });

    // Act
    let checked = central_engine_model::check_transitions::<ScheduleMachine>(
        cases,
        &mut context(at("2026-12-02T10:00:00Z"), &mut SequenceIds(0x500)),
    );

    // Assert: every edge reached is declared, and every declared edge is reached.
    assert_eq!(checked, Ok(()));
}

#[test]
fn a_firing_with_a_non_uuid_v7_source_is_refused() {
    // Arrange
    let schedule = five_minutely();
    let mut ids = VersionFourIds;

    // Act
    let refused = ScheduleMachine::transition(
        &schedule,
        due("2026-12-02T10:00:00Z"),
        &mut context(at("2026-12-02T10:00:00Z"), &mut ids),
    );

    // Assert
    assert_eq!(
        refused,
        Err(TransitionError::Domain(
            ScheduleRefusal::InvalidIdentifier {}
        ))
    );
}

#[test]
fn last_mark_fires_during_normal_alarm_latency_but_not_after_the_grace_period() {
    let schedule = admitted(
        TimingRule::At {
            at: at("2026-12-02T10:00:00Z"),
        },
        ScheduleEnd::At {
            at: at("2026-12-02T10:00:00Z"),
        },
        "2026-12-02T09:55:00Z",
    );
    for (sample, expected_to_fire) in [
        ("2026-12-02T10:00:10Z", true),
        ("2026-12-02T10:00:50Z", true),
        ("2026-12-02T10:00:50.001Z", false),
    ] {
        let (next, effects) = step(&schedule, due("2026-12-02T10:00:00Z"), sample).unwrap();
        assert_eq!(next.state, ScheduleLifecycleState::Finished);
        assert_eq!(
            effects
                .iter()
                .any(|effect| matches!(effect, ScheduleEffect::RecordRun(_))),
            expected_to_fire
        );
    }
}
