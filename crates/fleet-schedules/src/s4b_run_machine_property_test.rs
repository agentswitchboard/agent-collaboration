//! Hegel properties over arbitrary run event sequences, stale reports, late reports and alarms
//! included, for runs recorded at their mark or hours after it, taken up late after their marks:
//! at most the first try and three retries are sent, no retry is ever set after the first try's
//! mark plus fifteen minutes, no start is sent after the take-up deadline (fifty seconds later),
//! the run starts when the Mac accepted the turn and its
//! timeout counts from then, a stale report changes nothing, an ended run never moves, the
//! frozen instruction and timeout never change, and a timeout never stops the session.
use super::{
    EngineTime, MacConnection, MissedReason, RunFailureSummary, RunStart, ScheduleRefusal,
    ScheduleRunEffect, ScheduleRunEvent, ScheduleRunMachine, ScheduleRunRecord, ScheduleRunState,
    StartAttempt, StartFailureReason, TransitionError,
};
use crate::s4b_schedule_model::RunTimeoutSeconds;
use crate::s4b_test_fixtures::{five_minutely, run_of};
use central_engine_model::{EventTag, StateTag};
use central_engine_test_support::{checked_step, reach::ReachTracker};
use chrono::Duration;
use hegel::generators as gs;

fn mac(connected: bool) -> MacConnection {
    if connected {
        MacConnection::Connected
    } else {
        MacConnection::Offline
    }
}

fn reason(index: u8) -> StartFailureReason {
    match index {
        0 => StartFailureReason::MacOffline,
        1 => StartFailureReason::SessionBusy,
        2 => StartFailureReason::SessionBlocked,
        4 => StartFailureReason::InternalFault,
        5 => StartFailureReason::CentralBusy,
        _ => StartFailureReason::SessionGone,
    }
}

#[test]
fn a_connected_run_times_out_and_an_offline_run_exhausts_three_retries() {
    let due = &run_of(&five_minutely(), ScheduleRunState::Due {});
    let mark = due.due_at;
    let attempt = StartAttempt::AT_MARK;
    let dispatch = |mac| ScheduleRunEvent::DispatchAttempt { mac };
    let (starting, effects) =
        checked_step::<ScheduleRunMachine>(due, dispatch(MacConnection::Connected), mark, 0)
            .unwrap();
    assert_eq!(starting.state, ScheduleRunState::Starting { attempt });
    assert_eq!(
        effects,
        [ScheduleRunEffect::SendStartToMac(RunStart {
            run_id: due.run_id.clone(),
            schedule_id: due.schedule_id.clone(),
            target: due.target.clone(),
            instruction_text: due.instruction_text.clone(),
            due_at: mark,
            attempt,
            timeout: due.effective_timeout,
            recovery: false,
        })]
    );

    let accepted_at = mark + Duration::seconds(1);
    let heard_at = mark + Duration::seconds(3);
    let accept = |attempt| ScheduleRunEvent::TurnAccepted {
        attempt,
        accepted_at,
    };
    assert_eq!(
        checked_step::<ScheduleRunMachine>(&starting, accept(StartAttempt::LAST), heard_at, 0),
        Err(TransitionError::Stale),
    );
    let (running, effects) =
        checked_step::<ScheduleRunMachine>(&starting, accept(attempt), heard_at, 0).unwrap();
    let timeout_at = accepted_at + due.effective_timeout.duration();
    assert_eq!(
        running.state,
        ScheduleRunState::Running {
            started_at: accepted_at,
            timeout_at
        }
    );
    assert_eq!(effects, [ScheduleRunEffect::ScheduleTimeoutAt(timeout_at)]);
    let (timed_out, effects) = checked_step::<ScheduleRunMachine>(
        &running,
        ScheduleRunEvent::TimeoutDue { at: timeout_at },
        timeout_at,
        0,
    )
    .unwrap();
    assert_eq!(
        timed_out.state,
        ScheduleRunState::TimedOut {
            started_at: accepted_at,
            timed_out_at: timeout_at
        }
    );
    assert_eq!(effects, [ScheduleRunEffect::ClearSchedule]);

    let (mut offline, mut effects) =
        checked_step::<ScheduleRunMachine>(due, dispatch(MacConnection::Offline), mark, 0).unwrap();
    for retry in 1..=3_u8 {
        let retry_at = mark + Duration::minutes(5 * i64::from(retry));
        let retries_used = StartAttempt::try_from(retry).unwrap();
        assert_eq!(
            offline.state,
            ScheduleRunState::Retrying {
                retries_used,
                next_retry_at: retry_at,
                last_reason: StartFailureReason::MacOffline,
            }
        );
        assert_eq!(offline.retry_count, retries_used);
        assert_eq!(effects, [ScheduleRunEffect::ScheduleRetryAt(retry_at)]);
        (offline, effects) = checked_step::<ScheduleRunMachine>(
            &offline,
            ScheduleRunEvent::RetryDue {
                mark: retry_at,
                mac: MacConnection::Offline,
            },
            retry_at,
            0,
        )
        .unwrap();
    }
    assert_eq!(
        offline.state,
        ScheduleRunState::Missed {
            missed_at: mark + Duration::minutes(15),
            reason: MissedReason::MacOffline,
        }
    );
    assert_eq!(offline.retry_count, StartAttempt::LAST);
    assert_eq!(effects, [ScheduleRunEffect::ClearSchedule]);
}

#[test]
fn run_sequences_keep_every_s4b_run_invariant() {
    let mut reach = ReachTracker::new(&[
        "dispatch",
        "accepted turn",
        "finished",
        "failed",
        "timeout",
        "retry scheduled",
        "offline retry",
        "start rejected",
        "missed",
        "late take-up",
        "catch-up started",
        "catch-up retry scheduled",
        "recovery sent",
        "recovery rescheduled",
        "recovery expired",
        "wrong attempt refused",
        "stale refused",
        "ended run refused",
    ]);
    hegel::Hegel::new(|case| {
        // One run Central records before the next five-minute mark, and one it reaches five
        // minutes to five hours late.
        for late in [0..=299_999, 300_000..=18_000_000] {
            run_history(&case, late, &mut reach);
        }
    })
    // Enough histories that a rare step, such as an answer for another try, is never left out.
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reach.assert_all_reached();
}

fn run_history(
    case: &hegel::TestCase,
    late_millis: std::ops::RangeInclusive<i64>,
    reach: &mut ReachTracker,
) {
    let mut schedule = five_minutely();
    let timeout = i64::from(case.draw(gs::integers::<u32>().min_value(60).max_value(7_200)));
    schedule.run_timeout = RunTimeoutSeconds::try_from(
        u32::try_from(timeout).unwrap_or_else(|error| panic!("fixture: {error:?}")),
    )
    .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let mut run = run_of(&schedule, ScheduleRunState::Due {});
    let late = Duration::milliseconds(
        case.draw(
            gs::integers::<i64>()
                .min_value(*late_millis.start())
                .max_value(*late_millis.end()),
        ),
    );
    run.created_at += late;
    run.updated_at = run.created_at;
    // The tries count from the last five-minute mark that had passed when it was recorded.
    let first_try = run.due_at
        + Duration::minutes(5)
            * i32::try_from(late.num_seconds() / 300)
                .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let is_catch_up = first_try > run.due_at;
    let mut now = run.created_at;
    let mut alarm = Some(run.due_at);
    let deadline = first_try + Duration::seconds(950);
    let mut sent = Vec::new();
    for step in 0..case.draw(gs::integers::<u64>().min_value(1).max_value(80)) {
        now += Duration::seconds(case.draw(gs::integers::<i64>().min_value(0).max_value(600)));
        let event = draw_run_event(case, &run, alarm, &mut now);
        let result = checked_step::<ScheduleRunMachine>(&run, event.clone(), now, step * 4);
        let expected = expected_run_step(&run, &event, now, alarm, timeout, first_try);
        match expected {
            Ok((state, retries, effect, label)) => {
                let mut next = run.clone();
                next.state = state;
                next.retry_count = retries;
                next.updated_at = now;
                let (observed, effects) =
                    result.unwrap_or_else(|error| panic!("fixture: {error:?}"));
                assert_eq!(observed, next, "{event:?}");
                assert_eq!(
                    effects.as_slice(),
                    std::slice::from_ref(&effect),
                    "{event:?}"
                );
                let [emitted] = effects.as_slice() else {
                    panic!("one effect per accepted event: {event:?}");
                };
                alarm = match emitted {
                    ScheduleRunEffect::ScheduleRetryAt(at)
                    | ScheduleRunEffect::ScheduleTimeoutAt(at)
                    | ScheduleRunEffect::ScheduleRecoveryAt(at) => Some(*at),
                    ScheduleRunEffect::ClearSchedule => None,
                    // Sending a start records its send time. Recovery is due one minute later,
                    // capped at the first millisecond outside the take-up window.
                    ScheduleRunEffect::SendStartToMac(start) => {
                        if !start.recovery {
                            sent.push(start.attempt);
                        }
                        Some(recovery_alarm(now, deadline))
                    }
                };
                reach.mark(label);
                if is_catch_up && label == "dispatch" {
                    reach.mark("catch-up started");
                }
                if is_catch_up && matches!(label, "retry scheduled" | "offline retry") {
                    reach.mark("catch-up retry scheduled");
                }
                if matches!(event, ScheduleRunEvent::StartRejected { .. }) {
                    reach.mark("start rejected");
                }
                run = observed;
            }
            Err((refusal, label)) => {
                assert_eq!(result, Err(refusal), "{event:?}");
                reach.mark(label);
            }
        }
    }
    assert!(
        sent.len() <= 4,
        "initial start and three retries at most: {sent:?}"
    );
    assert!(
        sent.windows(2).all(|pair| pair[0] < pair[1]),
        "each new try is sent in order: {sent:?}"
    );
}

fn draw_run_event(
    case: &hegel::TestCase,
    run: &ScheduleRunRecord,
    alarm: Option<EngineTime>,
    now: &mut EngineTime,
) -> ScheduleRunEvent {
    let faithful = case.draw(gs::integers::<u8>().max_value(3)) != 0;
    let kind = if faithful {
        match run.state {
            ScheduleRunState::Due {} => 0,
            ScheduleRunState::Starting { .. } => {
                [1, 2, 7][case.draw(gs::integers::<usize>().max_value(2))]
            }
            ScheduleRunState::Retrying { .. } => 3,
            ScheduleRunState::Running { .. } => 4 + case.draw(gs::integers::<u8>().max_value(2)),
            ScheduleRunState::Finished { .. }
            | ScheduleRunState::TimedOut { .. }
            | ScheduleRunState::Failed { .. }
            | ScheduleRunState::StartUnconfirmed { .. }
            | ScheduleRunState::Missed { .. } => case.draw(gs::integers::<u8>().max_value(7)),
        }
    } else {
        case.draw(gs::integers::<u8>().max_value(7))
    };
    let aligned = alarm.unwrap_or(*now);
    let mark = if faithful {
        if matches!(kind, 0 | 3 | 6 | 7) {
            let delay = Duration::milliseconds(
                case.draw(gs::integers::<i64>().min_value(0).max_value(120_000)),
            );
            *now = (*now).max(aligned + delay);
        }
        aligned
    } else {
        aligned + Duration::minutes(case.draw(gs::integers::<i64>().min_value(-5).max_value(5)))
    };
    let attempt = if faithful && let ScheduleRunState::Starting { attempt } = run.state {
        attempt
    } else {
        StartAttempt::try_from(case.draw(gs::integers::<u8>().max_value(3)))
            .unwrap_or_else(|error| panic!("fixture: {error:?}"))
    };
    match kind {
        0 => ScheduleRunEvent::DispatchAttempt {
            mac: mac(case.draw(gs::booleans())),
        },
        1 => ScheduleRunEvent::TurnAccepted {
            attempt,
            accepted_at: *now
                + Duration::seconds(
                    case.draw(gs::integers::<i64>().min_value(-900).max_value(120)),
                ),
        },
        2 => ScheduleRunEvent::StartRejected {
            attempt,
            reason: reason(case.draw(gs::integers::<u8>().max_value(5))),
        },
        3 => ScheduleRunEvent::RetryDue {
            mark,
            mac: mac(case.draw(gs::booleans())),
        },
        4 => ScheduleRunEvent::TurnFinished,
        5 => ScheduleRunEvent::TurnFailed {
            reason: RunFailureSummary::try_from("the turn failed".to_owned())
                .unwrap_or_else(|error| panic!("fixture: {error:?}")),
        },
        6 => ScheduleRunEvent::TimeoutDue { at: mark },
        _ => ScheduleRunEvent::RecoverStart {
            mac: mac(case.draw(gs::booleans())),
        },
    }
}

type ExpectedRunStep = Result<
    (
        ScheduleRunState,
        StartAttempt,
        ScheduleRunEffect,
        &'static str,
    ),
    (TransitionError<ScheduleRefusal>, &'static str),
>;

fn expected_run_step(
    run: &ScheduleRunRecord,
    event: &ScheduleRunEvent,
    now: EngineTime,
    alarm: Option<EngineTime>,
    timeout: i64,
    first_try: EngineTime,
) -> ExpectedRunStep {
    let deadline = first_try + Duration::seconds(950);
    use ScheduleRunEvent::{
        DispatchAttempt, RecoverStart, RetryDue, StartRejected, TimeoutDue, TurnAccepted,
        TurnFailed, TurnFinished,
    };
    use ScheduleRunState as State;
    if matches!(
        run.state,
        State::Finished { .. }
            | State::TimedOut { .. }
            | State::Failed { .. }
            | State::StartUnconfirmed { .. }
            | State::Missed { .. }
    ) {
        return Err((
            TransitionError::NotAllowed {
                state: run.state_tag(),
                event: event.event_tag(),
            },
            "ended run refused",
        ));
    }
    let clear = |state, label| {
        Ok((
            state,
            run.retry_count,
            ScheduleRunEffect::ClearSchedule,
            label,
        ))
    };
    let missed = |reason| State::Missed {
        missed_at: now,
        reason,
    };
    let try_start = |attempt, mac, late_reason| {
        if now > deadline {
            Ok((
                missed(late_reason),
                attempt,
                ScheduleRunEffect::ClearSchedule,
                "late take-up",
            ))
        } else if mac == MacConnection::Offline {
            Ok(expected_retry(
                first_try,
                attempt,
                StartFailureReason::MacOffline,
                now,
            ))
        } else {
            Ok((
                State::Starting { attempt },
                attempt,
                expected_start(run, attempt, false),
                "dispatch",
            ))
        }
    };
    match (&run.state, event) {
        (State::Due {}, DispatchAttempt { mac }) if now >= run.due_at => {
            let reason = if *mac == MacConnection::Offline {
                MissedReason::MacOffline
            } else {
                MissedReason::RetryWindowExpired
            };
            try_start(StartAttempt::AT_MARK, *mac, reason)
        }
        (
            State::Retrying {
                retries_used,
                last_reason,
                ..
            },
            RetryDue { mark, mac },
        ) if alarm == Some(*mark) && now >= *mark => {
            try_start(*retries_used, *mac, expected_missed_reason(*last_reason))
        }
        (State::Starting { .. }, RecoverStart { .. }) if now > deadline => clear(
            State::StartUnconfirmed { expired_at: now },
            "recovery expired",
        ),
        (State::Starting { attempt }, RecoverStart { mac })
            if alarm.is_some_and(|at| now >= at) =>
        {
            let (effect, label) = if *mac == MacConnection::Connected {
                (expected_start(run, *attempt, true), "recovery sent")
            } else {
                (
                    ScheduleRunEffect::ScheduleRecoveryAt(recovery_alarm(now, deadline)),
                    "recovery rescheduled",
                )
            };
            Ok((run.state.clone(), *attempt, effect, label))
        }
        (
            State::Starting { attempt },
            TurnAccepted {
                attempt: reported,
                accepted_at,
            },
        ) if attempt == reported => {
            let started_at = (*accepted_at).clamp(run.due_at, now);
            let timeout_at = started_at + Duration::seconds(timeout);
            Ok((
                State::Running {
                    started_at,
                    timeout_at,
                },
                *attempt,
                ScheduleRunEffect::ScheduleTimeoutAt(timeout_at),
                "accepted turn",
            ))
        }
        (
            State::Starting { attempt },
            StartRejected {
                attempt: reported,
                reason,
            },
        ) if attempt == reported => Ok(expected_retry(first_try, *attempt, *reason, now)),
        (State::Starting { .. }, TurnAccepted { .. } | StartRejected { .. }) => {
            Err((TransitionError::Stale, "wrong attempt refused"))
        }
        (State::Running { started_at, .. }, TimeoutDue { at })
            if alarm == Some(*at) && now >= *at =>
        {
            clear(
                State::TimedOut {
                    started_at: *started_at,
                    timed_out_at: now,
                },
                "timeout",
            )
        }
        (State::Running { started_at, .. }, TurnFinished | TurnFailed { .. })
            if alarm.is_some_and(|at| now >= at) =>
        {
            clear(
                State::TimedOut {
                    started_at: *started_at,
                    timed_out_at: now,
                },
                "timeout",
            )
        }
        (State::Running { started_at, .. }, TurnFinished) => clear(
            State::Finished {
                started_at: *started_at,
                finished_at: now,
            },
            "finished",
        ),
        (State::Running { started_at, .. }, TurnFailed { reason }) => clear(
            State::Failed {
                started_at: *started_at,
                finished_at: now,
                reason: reason.clone(),
            },
            "failed",
        ),
        _ => Err((TransitionError::Stale, "stale refused")),
    }
}

fn expected_retry(
    first_try: EngineTime,
    attempt: StartAttempt,
    reason: StartFailureReason,
    now: EngineTime,
) -> (
    ScheduleRunState,
    StartAttempt,
    ScheduleRunEffect,
    &'static str,
) {
    let elapsed = (now - first_try).num_seconds();
    let next_slot = elapsed.div_euclid(300) + 1;
    if next_slot > i64::from(attempt.get()) && next_slot <= 3 {
        let retry = StartAttempt::try_from(
            u8::try_from(next_slot).unwrap_or_else(|error| panic!("fixture: {error:?}")),
        )
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
        let at = first_try + Duration::seconds(next_slot * 300);
        let state = ScheduleRunState::Retrying {
            retries_used: retry,
            next_retry_at: at,
            last_reason: reason,
        };
        let label = if reason == StartFailureReason::MacOffline {
            "offline retry"
        } else {
            "retry scheduled"
        };
        (state, retry, ScheduleRunEffect::ScheduleRetryAt(at), label)
    } else {
        (
            ScheduleRunState::Missed {
                missed_at: now,
                reason: expected_missed_reason(reason),
            },
            attempt,
            ScheduleRunEffect::ClearSchedule,
            "missed",
        )
    }
}

fn expected_missed_reason(reason: StartFailureReason) -> MissedReason {
    match reason {
        StartFailureReason::MacOffline => MissedReason::MacOffline,
        StartFailureReason::CentralBusy => MissedReason::CentralBusy,
        StartFailureReason::SessionBusy => MissedReason::SessionBusy,
        StartFailureReason::InternalFault => MissedReason::InternalFault,
        StartFailureReason::SessionBlocked => MissedReason::SessionBlocked,
        StartFailureReason::SessionGone => MissedReason::SessionGone,
    }
}

fn expected_start(
    run: &ScheduleRunRecord,
    attempt: StartAttempt,
    recovery: bool,
) -> ScheduleRunEffect {
    ScheduleRunEffect::SendStartToMac(RunStart {
        run_id: run.run_id.clone(),
        schedule_id: run.schedule_id.clone(),
        target: run.target.clone(),
        instruction_text: run.instruction_text.clone(),
        due_at: run.due_at,
        attempt,
        timeout: run.effective_timeout,
        recovery,
    })
}

fn recovery_alarm(now: EngineTime, deadline: EngineTime) -> EngineTime {
    (now + Duration::seconds(60)).min(deadline + Duration::milliseconds(1))
}
