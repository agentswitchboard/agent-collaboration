//! Each run edge on the schedules page, with its fences: a report for another try, a retry or
//! timeout alarm for another mark, and any event after the run ended change nothing.
use super::*;
use crate::s4b_test_fixtures::{at, five_minutely, run_of};
use central_engine_test_support::checked_step;

fn step(run: &ScheduleRunRecord, event: ScheduleRunEvent, now: &str) -> Step {
    checked_step::<ScheduleRunMachine>(run, event, at(now), 0x800)
}

fn attempt(value: u8) -> StartAttempt {
    StartAttempt::try_from(value).unwrap()
}

fn due_run() -> ScheduleRunRecord {
    run_of(&five_minutely(), ScheduleRunState::Due {})
}

fn dispatched(mac: MacConnection) -> (ScheduleRunRecord, Vec<ScheduleRunEffect>) {
    step(
        &due_run(),
        ScheduleRunEvent::DispatchAttempt { mac },
        "2026-12-02T10:00:00Z",
    )
    .unwrap()
}

fn retrying(retries_used: u8, next_retry_at: &str) -> ScheduleRunRecord {
    let mut run = due_run();
    run.retry_count = attempt(retries_used);
    run.state = ScheduleRunState::Retrying {
        retries_used: attempt(retries_used),
        next_retry_at: at(next_retry_at),
        last_reason: StartFailureReason::SessionBusy,
    };
    run
}

#[test]
fn a_connected_mac_is_sent_the_frozen_instruction_for_the_try_at_the_mark() {
    // Act
    let (starting, effects) = dispatched(MacConnection::Connected);

    // Assert
    let run = due_run();
    assert_eq!(
        starting.state,
        ScheduleRunState::Starting {
            attempt: StartAttempt::AT_MARK
        }
    );
    assert_eq!(
        effects,
        vec![ScheduleRunEffect::SendStartToMac(RunStart {
            due_at: run.due_at,
            timeout: run.effective_timeout,
            recovery: false,
            run_id: run.run_id,
            schedule_id: run.schedule_id,
            target: run.target,
            instruction_text: run.instruction_text,
            attempt: StartAttempt::AT_MARK,
        })]
    );
}

#[test]
fn an_offline_mac_uses_the_first_retry_at_the_next_mark() {
    // Act
    let (retrying, effects) = dispatched(MacConnection::Offline);

    // Assert
    assert_eq!(
        retrying.state,
        ScheduleRunState::Retrying {
            retries_used: attempt(1),
            next_retry_at: at("2026-12-02T10:05:00Z"),
            last_reason: StartFailureReason::MacOffline,
        }
    );
    assert_eq!(retrying.retry_count, attempt(1));
    assert_eq!(
        effects,
        vec![ScheduleRunEffect::ScheduleRetryAt(at(
            "2026-12-02T10:05:00Z"
        ))]
    );
}

#[test]
fn an_accepted_turn_runs_until_its_timeout_counted_from_acceptance() {
    // Arrange: the run waited fifteen minutes for its last retry before the turn was accepted.
    let (starting, _) = step(
        &retrying(3, "2026-12-02T10:15:00Z"),
        ScheduleRunEvent::RetryDue {
            mark: at("2026-12-02T10:15:00Z"),
            mac: MacConnection::Connected,
        },
        "2026-12-02T10:15:00Z",
    )
    .unwrap();

    // Act
    let stale = step(
        &starting,
        ScheduleRunEvent::TurnAccepted {
            attempt: attempt(2),
            accepted_at: at("2026-12-02T10:16:00Z"),
        },
        "2026-12-02T10:16:00Z",
    );
    let (running, effects) = step(
        &starting,
        ScheduleRunEvent::TurnAccepted {
            attempt: attempt(3),
            accepted_at: at("2026-12-02T10:16:00Z"),
        },
        "2026-12-02T10:16:00Z",
    )
    .unwrap();

    // Assert
    assert_eq!(stale, Err(TransitionError::Stale));
    assert_eq!(
        running.state,
        ScheduleRunState::Running {
            started_at: at("2026-12-02T10:16:00Z"),
            timeout_at: at("2026-12-02T11:16:00Z"),
        }
    );
    assert_eq!(
        effects,
        vec![ScheduleRunEffect::ScheduleTimeoutAt(at(
            "2026-12-02T11:16:00Z"
        ))]
    );
}

#[test]
fn a_rejected_start_retries_three_times_then_is_missed_with_its_reason() {
    for (reason, expected) in [
        (StartFailureReason::CentralBusy, MissedReason::CentralBusy),
        (StartFailureReason::SessionBusy, MissedReason::SessionBusy),
    ] {
        // Arrange
        let (mut run, _) = dispatched(MacConnection::Connected);
        let mut now = at("2026-12-02T10:00:00Z");
        let mut sent = 1;

        // Act: every try is rejected with the same reason.
        while let ScheduleRunState::Starting { attempt } = run.state {
            let (rejected, _) = checked_step::<ScheduleRunMachine>(
                &run,
                ScheduleRunEvent::StartRejected { attempt, reason },
                now,
                1,
            )
            .unwrap();
            run = rejected;
            if let ScheduleRunState::Retrying { next_retry_at, .. } = run.state {
                now = next_retry_at;
                let (started, _) = checked_step::<ScheduleRunMachine>(
                    &run,
                    ScheduleRunEvent::RetryDue {
                        mark: next_retry_at,
                        mac: MacConnection::Connected,
                    },
                    now,
                    2,
                )
                .unwrap();
                run = started;
                sent += 1;
            }
        }

        // Assert: the mark and three retries, fifteen minutes in all.
        assert_eq!(sent, 4);
        assert_eq!(
            run.state,
            ScheduleRunState::Missed {
                missed_at: at("2026-12-02T10:15:00Z"),
                reason: expected,
            }
        );
        assert_eq!(run.retry_count, StartAttempt::LAST);
    }
}

#[test]
fn a_mac_offline_at_the_last_retry_misses_the_run() {
    // Act
    let (missed, effects) = step(
        &retrying(3, "2026-12-02T10:15:00Z"),
        ScheduleRunEvent::RetryDue {
            mark: at("2026-12-02T10:15:00Z"),
            mac: MacConnection::Offline,
        },
        // The Engine takes the 10:15 retry up thirty seconds late, within its take-up grace:
        // the try runs, finds the Mac offline, and no mark is left.
        "2026-12-02T10:15:30Z",
    )
    .unwrap();
    let offline_again = step(
        &retrying(1, "2026-12-02T10:05:00Z"),
        ScheduleRunEvent::RetryDue {
            mark: at("2026-12-02T10:05:00Z"),
            mac: MacConnection::Offline,
        },
        "2026-12-02T10:07:00Z",
    )
    .unwrap();

    // Assert
    assert_eq!(
        missed.state,
        ScheduleRunState::Missed {
            missed_at: at("2026-12-02T10:15:30Z"),
            reason: MissedReason::MacOffline,
        }
    );
    assert_eq!(effects, vec![ScheduleRunEffect::ClearSchedule]);
    assert_eq!(
        offline_again.0.state,
        ScheduleRunState::Retrying {
            retries_used: attempt(2),
            next_retry_at: at("2026-12-02T10:10:00Z"),
            last_reason: StartFailureReason::MacOffline,
        }
    );
}

#[test]
fn a_retry_alarm_for_another_mark_or_before_its_mark_is_stale() {
    // Arrange
    let run = retrying(1, "2026-12-02T10:05:00Z");
    let event = |mark: &str| ScheduleRunEvent::RetryDue {
        mark: at(mark),
        mac: MacConnection::Connected,
    };

    // Act
    let other_mark = step(&run, event("2026-12-02T10:10:00Z"), "2026-12-02T10:10:00Z");
    let early = step(&run, event("2026-12-02T10:05:00Z"), "2026-12-02T10:04:00Z");

    // Assert
    assert_eq!(other_mark, Err(TransitionError::Stale));
    assert_eq!(early, Err(TransitionError::Stale));
}

fn running() -> ScheduleRunRecord {
    run_of(
        &five_minutely(),
        ScheduleRunState::Running {
            started_at: at("2026-12-02T10:01:00Z"),
            timeout_at: at("2026-12-02T11:01:00Z"),
        },
    )
}

#[test]
fn a_running_turn_finishes_fails_or_times_out_without_a_stop() {
    // Arrange
    let reason = RunFailureSummary::try_from("the model refused".to_owned()).unwrap();

    // Act
    let finished = step(
        &running(),
        ScheduleRunEvent::TurnFinished,
        "2026-12-02T10:30:00Z",
    );
    let failed = step(
        &running(),
        ScheduleRunEvent::TurnFailed {
            reason: reason.clone(),
        },
        "2026-12-02T10:31:00Z",
    );
    let early_timeout = step(
        &running(),
        ScheduleRunEvent::TimeoutDue {
            at: at("2026-12-02T11:01:00Z"),
        },
        "2026-12-02T11:00:00Z",
    );
    let other_timeout = step(
        &running(),
        ScheduleRunEvent::TimeoutDue {
            at: at("2026-12-02T11:05:00Z"),
        },
        "2026-12-02T11:05:00Z",
    );
    let timed_out = step(
        &running(),
        ScheduleRunEvent::TimeoutDue {
            at: at("2026-12-02T11:01:00Z"),
        },
        "2026-12-02T11:01:00Z",
    );

    // Assert
    let started_at = at("2026-12-02T10:01:00Z");
    assert_eq!(
        finished.unwrap(),
        (
            ScheduleRunRecord {
                state: ScheduleRunState::Finished {
                    started_at,
                    finished_at: at("2026-12-02T10:30:00Z"),
                },
                updated_at: at("2026-12-02T10:30:00Z"),
                ..running()
            },
            vec![ScheduleRunEffect::ClearSchedule]
        )
    );
    assert_eq!(
        failed.unwrap().0.state,
        ScheduleRunState::Failed {
            started_at,
            finished_at: at("2026-12-02T10:31:00Z"),
            reason,
        }
    );
    assert_eq!(early_timeout, Err(TransitionError::Stale));
    assert_eq!(other_timeout, Err(TransitionError::Stale));
    assert_eq!(
        timed_out.unwrap(),
        (
            ScheduleRunRecord {
                state: ScheduleRunState::TimedOut {
                    started_at,
                    timed_out_at: at("2026-12-02T11:01:00Z"),
                },
                updated_at: at("2026-12-02T11:01:00Z"),
                ..running()
            },
            vec![ScheduleRunEffect::ClearSchedule]
        )
    );
}

#[test]
fn an_ended_run_takes_no_event() {
    // Arrange
    let (ended, _) = step(
        &running(),
        ScheduleRunEvent::TurnFinished,
        "2026-12-02T10:30:00Z",
    )
    .unwrap();

    // Act
    let again = step(
        &ended,
        ScheduleRunEvent::TurnFinished,
        "2026-12-02T10:31:00Z",
    );
    let dispatch = step(
        &ended,
        ScheduleRunEvent::DispatchAttempt {
            mac: MacConnection::Connected,
        },
        "2026-12-02T10:31:00Z",
    );

    // Assert
    assert_eq!(
        again,
        Err(TransitionError::NotAllowed {
            state: "finished",
            event: "turn_finished",
        })
    );
    assert_eq!(
        dispatch,
        Err(TransitionError::NotAllowed {
            state: "finished",
            event: "dispatch_attempt",
        })
    );
}

fn with_state(retry_count: u8, state: ScheduleRunState) -> ScheduleRunRecord {
    let mut run = due_run();
    run.retry_count = attempt(retry_count);
    run.state = state;
    run
}

/// The fixture run moved to an earlier mark, so at the same instant its retry window is spent.
fn due_earlier(mut run: ScheduleRunRecord, due: &str) -> ScheduleRunRecord {
    run.due_at = at(due);
    run.created_at = at(due);
    run.updated_at = at(due);
    run
}

#[test]
fn every_run_state_event_pair_matches_the_declared_edges() {
    // Arrange: at 10:10, a run in every state, with the tries, retry marks and timeout that let
    // each declared edge be taken; the run's timeout is ten minutes. A run due at 09:50 or
    // 09:55 has no retry mark left at 10:10, so its failures are missed.
    let mut schedule = five_minutely();
    schedule.run_timeout = crate::s4b_schedule_model::RunTimeoutSeconds::try_from(600).unwrap();
    let running = ScheduleRunState::Running {
        started_at: at("2026-12-02T10:00:00Z"),
        timeout_at: at("2026-12-02T10:10:00Z"),
    };
    let started_at = at("2026-12-02T10:05:00Z");
    let mut last_retry_due = due_earlier(due_run(), "2026-12-02T09:55:00Z");
    last_retry_due.retry_count = attempt(3);
    last_retry_due.state = ScheduleRunState::Retrying {
        retries_used: attempt(3),
        next_retry_at: at("2026-12-02T10:10:00Z"),
        last_reason: StartFailureReason::SessionBusy,
    };
    let states = [
        due_run(),
        due_earlier(due_run(), "2026-12-02T09:50:00Z"),
        with_state(
            0,
            ScheduleRunState::Starting {
                attempt: attempt(0),
            },
        ),
        due_earlier(
            with_state(
                3,
                ScheduleRunState::Starting {
                    attempt: attempt(3),
                },
            ),
            "2026-12-02T09:50:00Z",
        ),
        retrying(2, "2026-12-02T10:10:00Z"),
        last_retry_due,
        run_of(&schedule, running),
        run_of(
            &schedule,
            ScheduleRunState::Running {
                started_at,
                timeout_at: at("2026-12-02T11:05:00Z"),
            },
        ),
        with_state(
            0,
            ScheduleRunState::Finished {
                started_at,
                finished_at: at("2026-12-02T10:10:00Z"),
            },
        ),
        with_state(
            0,
            ScheduleRunState::TimedOut {
                started_at,
                timed_out_at: at("2026-12-02T11:05:00Z"),
            },
        ),
        with_state(
            0,
            ScheduleRunState::Failed {
                started_at,
                finished_at: at("2026-12-02T10:10:00Z"),
                reason: RunFailureSummary::try_from("the turn failed".to_owned()).unwrap(),
            },
        ),
        with_state(
            3,
            ScheduleRunState::Missed {
                missed_at: at("2026-12-02T10:15:00Z"),
                reason: MissedReason::SessionBusy,
            },
        ),
    ];
    let mark = at("2026-12-02T10:10:00Z");
    let events = [
        ScheduleRunEvent::DispatchAttempt {
            mac: MacConnection::Connected,
        },
        ScheduleRunEvent::DispatchAttempt {
            mac: MacConnection::Offline,
        },
        ScheduleRunEvent::RecoverStart {
            mac: MacConnection::Connected,
        },
        ScheduleRunEvent::RecoverStart {
            mac: MacConnection::Offline,
        },
        ScheduleRunEvent::TurnAccepted {
            attempt: attempt(0),
            accepted_at: at("2026-12-02T10:06:00Z"),
        },
        ScheduleRunEvent::TurnAccepted {
            attempt: attempt(3),
            accepted_at: at("2026-12-02T10:06:00Z"),
        },
        ScheduleRunEvent::StartRejected {
            attempt: attempt(0),
            reason: StartFailureReason::SessionBusy,
        },
        ScheduleRunEvent::StartRejected {
            attempt: attempt(3),
            reason: StartFailureReason::SessionBusy,
        },
        ScheduleRunEvent::RetryDue {
            mark,
            mac: MacConnection::Connected,
        },
        ScheduleRunEvent::RetryDue {
            mark,
            mac: MacConnection::Offline,
        },
        ScheduleRunEvent::TurnFinished,
        ScheduleRunEvent::TurnFailed {
            reason: RunFailureSummary::try_from("the turn failed".to_owned()).unwrap(),
        },
        ScheduleRunEvent::TimeoutDue { at: mark },
    ];
    let cases = states.iter().flat_map(|state| {
        events
            .iter()
            .map(move |event| (state.clone(), event.clone()))
    });

    // Act
    let checked = central_engine_model::check_transitions::<ScheduleRunMachine>(
        cases,
        &mut crate::s4b_test_fixtures::context(
            mark,
            &mut crate::s4b_test_fixtures::SequenceIds(0x900),
        ),
    );

    // Assert: every edge reached is declared, and every declared edge is reached.
    assert_eq!(checked, Ok(()));
}

#[test]
fn a_dispatch_before_the_mark_or_a_report_in_the_wrong_state_is_stale() {
    // Act
    let early = step(
        &due_run(),
        ScheduleRunEvent::DispatchAttempt {
            mac: MacConnection::Connected,
        },
        "2026-12-02T09:59:00Z",
    );
    let accepted_while_due = step(
        &due_run(),
        ScheduleRunEvent::TurnAccepted {
            attempt: StartAttempt::AT_MARK,
            accepted_at: at("2026-12-02T10:00:00Z"),
        },
        "2026-12-02T10:00:00Z",
    );

    // Assert
    assert_eq!(early, Err(TransitionError::Stale));
    assert_eq!(accepted_while_due, Err(TransitionError::Stale));
}

#[test]
fn closing_a_target_prevents_both_the_first_start_and_a_later_retry() {
    let first = dispatched(MacConnection::SessionClosed);
    let mark = "2026-12-02T10:05:00Z";
    let retry = step(
        &retrying(1, mark),
        ScheduleRunEvent::RetryDue {
            mark: at(mark),
            mac: MacConnection::SessionClosed,
        },
        mark,
    )
    .unwrap();
    for (run, effects) in [first, retry] {
        assert!(matches!(
            run.state,
            ScheduleRunState::Missed {
                reason: MissedReason::SessionClosed,
                ..
            }
        ));
        assert_eq!(effects, vec![ScheduleRunEffect::ClearSchedule]);
    }
}
