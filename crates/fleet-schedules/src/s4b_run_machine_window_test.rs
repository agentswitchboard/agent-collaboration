//! Owner, 19 November: "A run is tried at its mark and at the three marks after it, then
//! recorded as missed. Fifteen minutes in all." And a run's start and timeout count from when
//! the Mac accepted its turn, however late Central hears of it.
use super::*;
use crate::s4b_test_fixtures::{at, five_minutely, run_of};
use central_engine_test_support::checked_step;

fn step(run: &ScheduleRunRecord, event: ScheduleRunEvent, now: &str) -> Step {
    checked_step::<ScheduleRunMachine>(run, event, at(now), 0xa00)
}

fn attempt(value: u8) -> StartAttempt {
    StartAttempt::try_from(value).unwrap()
}

/// A run due at 10:00 whose try `value` was sent to the Mac.
fn starting(value: u8) -> ScheduleRunRecord {
    let mut run = run_of(
        &five_minutely(),
        ScheduleRunState::Starting {
            attempt: attempt(value),
        },
    );
    run.retry_count = attempt(value);
    run
}

fn rejected(attempt: StartAttempt) -> ScheduleRunEvent {
    ScheduleRunEvent::StartRejected {
        attempt,
        reason: StartFailureReason::SessionBusy,
    }
}

#[test]
fn a_late_failure_retries_at_the_next_mark_within_fifteen_minutes_and_never_after() {
    // Act: the try at the 10:00 mark is rejected at 10:06, 10:14:59, 10:15 and 10:16.
    let at_10_06 = step(&starting(0), rejected(attempt(0)), "2026-12-02T10:06:00Z").unwrap();
    let at_10_14 = step(&starting(0), rejected(attempt(0)), "2026-12-02T10:14:59Z").unwrap();
    let at_10_15 = step(&starting(0), rejected(attempt(0)), "2026-12-02T10:15:00Z").unwrap();
    let at_10_16 = step(&starting(0), rejected(attempt(0)), "2026-12-02T10:16:00Z").unwrap();

    // Assert: the retry a mark stands for is its distance from 10:00; none after 10:15.
    assert_eq!(
        at_10_06,
        (
            ScheduleRunRecord {
                state: ScheduleRunState::Retrying {
                    retries_used: attempt(2),
                    next_retry_at: at("2026-12-02T10:10:00Z"),
                    last_reason: StartFailureReason::SessionBusy,
                },
                retry_count: attempt(2),
                updated_at: at("2026-12-02T10:06:00Z"),
                ..starting(0)
            },
            vec![ScheduleRunEffect::ScheduleRetryAt(at(
                "2026-12-02T10:10:00Z"
            ))]
        )
    );
    assert_eq!(
        at_10_14.1,
        vec![ScheduleRunEffect::ScheduleRetryAt(at(
            "2026-12-02T10:15:00Z"
        ))]
    );
    for (missed, when) in [
        (at_10_15, "2026-12-02T10:15:00Z"),
        (at_10_16, "2026-12-02T10:16:00Z"),
    ] {
        assert_eq!(
            missed.0.state,
            ScheduleRunState::Missed {
                missed_at: at(when),
                reason: MissedReason::SessionBusy,
            }
        );
        assert_eq!(missed.1, vec![ScheduleRunEffect::ClearSchedule]);
    }
}

#[test]
fn a_dispatch_or_retry_taken_up_after_the_window_with_the_mac_offline_is_missed() {
    // Arrange
    let due = run_of(&five_minutely(), ScheduleRunState::Due {});
    let offline = ScheduleRunEvent::DispatchAttempt {
        mac: MacConnection::Offline,
    };
    let mut second_retry = due.clone();
    second_retry.retry_count = attempt(2);
    second_retry.state = ScheduleRunState::Retrying {
        retries_used: attempt(2),
        next_retry_at: at("2026-12-02T10:10:00Z"),
        last_reason: StartFailureReason::MacOffline,
    };

    // Act
    let late_dispatch = step(&due, offline.clone(), "2026-12-02T10:16:00Z").unwrap();
    let in_window = step(&due, offline, "2026-12-02T10:12:00Z").unwrap();
    let late_alarm = step(
        &second_retry,
        ScheduleRunEvent::RetryDue {
            mark: at("2026-12-02T10:10:00Z"),
            mac: MacConnection::Offline,
        },
        "2026-12-02T10:17:00Z",
    )
    .unwrap();

    // Assert
    assert_eq!(
        late_dispatch.0.state,
        ScheduleRunState::Missed {
            missed_at: at("2026-12-02T10:16:00Z"),
            reason: MissedReason::MacOffline,
        }
    );
    assert_eq!(
        in_window.0.state,
        ScheduleRunState::Retrying {
            retries_used: attempt(3),
            next_retry_at: at("2026-12-02T10:15:00Z"),
            last_reason: StartFailureReason::MacOffline,
        }
    );
    assert_eq!(
        late_alarm.0.state,
        ScheduleRunState::Missed {
            missed_at: at("2026-12-02T10:17:00Z"),
            reason: MissedReason::MacOffline,
        }
    );
}

#[test]
fn a_connected_mac_is_never_sent_a_start_after_the_window_and_is_at_its_end() {
    // Arrange: a 10:00 run not yet tried, and one waiting on its last retry at 10:15.
    let due = run_of(&five_minutely(), ScheduleRunState::Due {});
    let mut last_retry = due.clone();
    last_retry.retry_count = attempt(3);
    last_retry.state = ScheduleRunState::Retrying {
        retries_used: attempt(3),
        next_retry_at: at("2026-12-02T10:15:00Z"),
        last_reason: StartFailureReason::SessionBlocked,
    };
    let connected = ScheduleRunEvent::DispatchAttempt {
        mac: MacConnection::Connected,
    };
    let retry_connected = ScheduleRunEvent::RetryDue {
        mark: at("2026-12-02T10:15:00Z"),
        mac: MacConnection::Connected,
    };

    // Act
    let late_dispatch = step(&due, connected.clone(), "2026-12-02T10:16:00Z").unwrap();
    let late_retry = step(&last_retry, retry_connected.clone(), "2026-12-02T10:16:00Z").unwrap();
    let dispatch_at_end = step(&due, connected, "2026-12-02T10:15:00Z").unwrap();
    let retry_at_end = step(&last_retry, retry_connected, "2026-12-02T10:15:00Z").unwrap();

    // Assert: at 10:16, past the take-up deadline, the run is missed and nothing is sent; at
    // 10:15 it is still tried.
    assert_eq!(
        late_dispatch,
        (
            ScheduleRunRecord {
                state: ScheduleRunState::Missed {
                    missed_at: at("2026-12-02T10:16:00Z"),
                    reason: MissedReason::RetryWindowExpired,
                },
                updated_at: at("2026-12-02T10:16:00Z"),
                ..due
            },
            vec![ScheduleRunEffect::ClearSchedule]
        )
    );
    assert_eq!(
        late_retry.0.state,
        ScheduleRunState::Missed {
            missed_at: at("2026-12-02T10:16:00Z"),
            reason: MissedReason::SessionBlocked,
        }
    );
    assert_eq!(late_retry.1, vec![ScheduleRunEffect::ClearSchedule]);
    assert_eq!(
        dispatch_at_end.0.state,
        ScheduleRunState::Starting {
            attempt: StartAttempt::AT_MARK
        }
    );
    assert!(matches!(
        dispatch_at_end.1.as_slice(),
        [ScheduleRunEffect::SendStartToMac(_)]
    ));
    assert_eq!(
        retry_at_end.0.state,
        ScheduleRunState::Starting {
            attempt: attempt(3)
        }
    );
}

#[test]
fn the_third_retry_taken_up_late_within_the_grace_is_still_sent_and_never_after_it() {
    // Arrange: a 10:00 run whose last retry is due at 10:15, with its Mac connected. The Engine
    // takes it up after the mark: milliseconds late, a batch late, at the 50-second grace, and
    // past it.
    let mut last_retry = run_of(&five_minutely(), ScheduleRunState::Due {});
    last_retry.retry_count = attempt(3);
    last_retry.state = ScheduleRunState::Retrying {
        retries_used: attempt(3),
        next_retry_at: at("2026-12-02T10:15:00Z"),
        last_reason: StartFailureReason::SessionBusy,
    };
    let retry = || ScheduleRunEvent::RetryDue {
        mark: at("2026-12-02T10:15:00Z"),
        mac: MacConnection::Connected,
    };
    assert_eq!(
        retry_takeup_deadline(last_retry.due_at),
        Some(at("2026-12-02T10:15:50Z")),
        "the take-up deadline is the window's end plus the batch look-ahead"
    );

    for within in [
        "2026-12-02T10:15:00.040Z",
        "2026-12-02T10:15:30Z",
        "2026-12-02T10:15:50Z",
    ] {
        // Act
        let (taken_up, effects) = step(&last_retry, retry(), within).unwrap();

        // Assert: the third retry runs and its start is sent.
        assert_eq!(
            taken_up.state,
            ScheduleRunState::Starting {
                attempt: attempt(3)
            },
            "taken up at {within}"
        );
        assert!(
            matches!(effects.as_slice(), [ScheduleRunEffect::SendStartToMac(start)] if start.attempt == attempt(3)),
            "taken up at {within}: {effects:?}"
        );
    }

    for past in ["2026-12-02T10:15:51Z", "2026-12-02T10:16:00Z"] {
        // Act
        let (missed, effects) = step(&last_retry, retry(), past).unwrap();

        // Assert: too late to count as the 10:15 try; nothing is sent.
        assert_eq!(
            missed.state,
            ScheduleRunState::Missed {
                missed_at: at(past),
                reason: MissedReason::SessionBusy,
            },
            "taken up at {past}"
        );
        assert_eq!(effects, vec![ScheduleRunEffect::ClearSchedule], "{past}");
    }
}

#[test]
fn a_stored_retry_past_the_window_or_off_its_mark_is_refused() {
    // Arrange
    let mut run = run_of(&five_minutely(), ScheduleRunState::Due {});
    let encoded = |retries: u8, next: &str, run: &mut ScheduleRunRecord| {
        run.retry_count = attempt(retries);
        run.state = ScheduleRunState::Retrying {
            retries_used: attempt(retries),
            next_retry_at: at(next),
            last_reason: StartFailureReason::SessionBusy,
        };
        serde_json::to_value(&*run).unwrap()
    };

    // Act
    let valid = encoded(2, "2026-12-02T10:10:00Z", &mut run);
    let past_window = encoded(3, "2026-12-02T10:20:00Z", &mut run);
    let off_its_mark = encoded(1, "2026-12-02T10:10:00Z", &mut run);

    // Assert
    assert!(serde_json::from_value::<ScheduleRunRecord>(valid).is_ok());
    assert!(serde_json::from_value::<ScheduleRunRecord>(past_window).is_err());
    assert!(serde_json::from_value::<ScheduleRunRecord>(off_its_mark).is_err());
}

#[test]
fn an_acceptance_keeps_the_macs_start_clamped_between_the_mark_and_centrals_now() {
    // Arrange: the try at 10:05 was accepted on the Mac at 10:05; Central hears at 10:12.
    let accepted = |accepted_at: &str| ScheduleRunEvent::TurnAccepted {
        attempt: attempt(1),
        accepted_at: at(accepted_at),
    };

    // Act
    let delayed = step(
        &starting(1),
        accepted("2026-12-02T10:05:00Z"),
        "2026-12-02T10:12:00Z",
    );
    let fast_clock = step(
        &starting(1),
        accepted("2026-12-02T10:20:00Z"),
        "2026-12-02T10:12:00Z",
    );
    // A Mac one second behind Central accepts the 10:00 try at 09:59:59 on its own clock.
    let slow_clock = step(
        &starting(0),
        ScheduleRunEvent::TurnAccepted {
            attempt: attempt(0),
            accepted_at: at("2026-12-02T09:59:59Z"),
        },
        "2026-12-02T10:00:01Z",
    );

    // Assert
    assert_eq!(
        delayed.unwrap(),
        (
            ScheduleRunRecord {
                state: ScheduleRunState::Running {
                    started_at: at("2026-12-02T10:05:00Z"),
                    timeout_at: at("2026-12-02T11:05:00Z"),
                },
                updated_at: at("2026-12-02T10:12:00Z"),
                ..starting(1)
            },
            vec![ScheduleRunEffect::ScheduleTimeoutAt(at(
                "2026-12-02T11:05:00Z"
            ))]
        )
    );
    assert_eq!(
        fast_clock.unwrap().0.state,
        ScheduleRunState::Running {
            started_at: at("2026-12-02T10:12:00Z"),
            timeout_at: at("2026-12-02T11:12:00Z"),
        },
        "a Mac clock ahead of Central's is clamped to Central's now"
    );
    assert_eq!(
        slow_clock.unwrap().0.state,
        ScheduleRunState::Running {
            started_at: at("2026-12-02T10:00:00Z"),
            timeout_at: at("2026-12-02T11:00:00Z"),
        },
        "a Mac clock behind Central's is clamped up to the run's mark, never left Starting"
    );
}

#[test]
fn an_acceptance_heard_after_its_timeout_times_out_at_the_macs_timeout() {
    // Act: accepted at 10:05, heard at 11:10, after the one-hour timeout at 11:05.
    let (running, effects) = step(
        &starting(1),
        ScheduleRunEvent::TurnAccepted {
            attempt: attempt(1),
            accepted_at: at("2026-12-02T10:05:00Z"),
        },
        "2026-12-02T11:10:00Z",
    )
    .unwrap();
    let (timed_out, _) = step(
        &running,
        ScheduleRunEvent::TimeoutDue {
            at: at("2026-12-02T11:05:00Z"),
        },
        "2026-12-02T11:10:00Z",
    )
    .unwrap();

    // Assert: the alarm is already due, and the run times out at once from the Mac's start.
    assert_eq!(
        effects,
        vec![ScheduleRunEffect::ScheduleTimeoutAt(at(
            "2026-12-02T11:05:00Z"
        ))]
    );
    assert_eq!(
        ScheduleRunMachine::next_due(&running),
        Some(at("2026-12-02T11:05:00Z"))
    );
    assert_eq!(
        timed_out.state,
        ScheduleRunState::TimedOut {
            started_at: at("2026-12-02T10:05:00Z"),
            timed_out_at: at("2026-12-02T11:10:00Z"),
        }
    );
}
