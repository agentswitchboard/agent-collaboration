//! Hegel properties over arbitrary run event sequences, stale reports, late reports and alarms
//! included, taken up late after their marks: at most the mark and three retries are sent, no
//! retry is ever set after the run's mark plus fifteen minutes, no start is sent after the
//! take-up deadline (fifty seconds later), the run starts when the Mac accepted the turn and its
//! timeout counts from then, a stale report changes nothing, an ended run never moves, the
//! frozen instruction and timeout never change, and a timeout never stops the session.
use super::*;
use crate::s4b_run_model::{RETRY_TAKEUP_GRACE, RETRY_WINDOW_SECONDS};
use crate::s4b_schedule_model::RunTimeoutSeconds;
use crate::s4b_test_fixtures::{at, five_minutely, run_of};
use central_engine_test_support::checked_step;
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
        _ => StartFailureReason::SessionGone,
    }
}

/// The try the run is waiting on, or a made-up one when it waits on none.
fn current_attempt(run: &ScheduleRunRecord) -> StartAttempt {
    match run.state {
        ScheduleRunState::Starting { attempt } => attempt,
        ScheduleRunState::Due {}
        | ScheduleRunState::Retrying { .. }
        | ScheduleRunState::Running { .. }
        | ScheduleRunState::Finished { .. }
        | ScheduleRunState::TimedOut { .. }
        | ScheduleRunState::Failed { .. }
        | ScheduleRunState::Missed { .. }
        | ScheduleRunState::StartUnconfirmed { .. } => StartAttempt::AT_MARK,
    }
}

#[hegel::test]
fn run_sequences_keep_every_s4b_run_invariant(case: hegel::TestCase) {
    let mut schedule = five_minutely();
    schedule.run_timeout = RunTimeoutSeconds::try_from(
        case.draw(gs::integers::<u32>().min_value(60).max_value(7_200)),
    )
    .unwrap();
    let mut run = run_of(&schedule, ScheduleRunState::Due {});
    let frozen = run.clone();
    let mut now = at("2026-12-02T10:00:00Z");
    let mut sent: Vec<StartAttempt> = Vec::new();
    for step in 0..u64::from(case.draw(gs::integers::<u8>().min_value(1).max_value(80))) {
        now += Duration::seconds(case.draw(gs::integers::<i64>().min_value(0).max_value(600)));
        let alarm = ScheduleRunMachine::next_due(&run);
        // Mostly the event the run waits for, at its alarm; otherwise any event, often stale.
        let faithful = case.draw(gs::integers::<u8>().max_value(3)) != 0;
        let (off_by, nudge) = if faithful {
            // The Engine takes a due try up after its mark, by up to two minutes (batch
            // spacing, run loading, a slow alarm), so takeups land on both sides of the deadline.
            if let Some(alarm) = alarm {
                let takeup_delay = Duration::milliseconds(
                    case.draw(gs::integers::<i64>().min_value(0).max_value(120_000)),
                );
                now = now.max(alarm + takeup_delay);
            }
            (Duration::zero(), 0)
        } else {
            (
                Duration::minutes(case.draw(gs::integers::<i64>().min_value(-5).max_value(5))),
                case.draw(gs::integers::<u8>().max_value(1)),
            )
        };
        let attempt = StartAttempt::try_from(current_attempt(&run).get().saturating_add(nudge))
            .unwrap_or(StartAttempt::LAST);
        let kind = if faithful {
            let choice = case.draw(gs::integers::<u8>().max_value(2));
            match run.state {
                ScheduleRunState::Due {} => 0,
                ScheduleRunState::Starting { .. } => 1 + choice.min(1),
                ScheduleRunState::Retrying { .. } => 3,
                ScheduleRunState::Running { .. } => 4 + choice,
                ScheduleRunState::Finished { .. }
                | ScheduleRunState::TimedOut { .. }
                | ScheduleRunState::Failed { .. }
                | ScheduleRunState::Missed { .. }
                | ScheduleRunState::StartUnconfirmed { .. } => choice,
            }
        } else {
            case.draw(gs::integers::<u8>().max_value(6))
        };
        let event = match kind {
            0 => ScheduleRunEvent::DispatchAttempt {
                mac: mac(case.draw(gs::booleans())),
            },
            // The Mac's acceptance time: usually before Central hears of it, sometimes before
            // the run was due (refused), sometimes ahead on a fast Mac clock (clamped).
            1 => ScheduleRunEvent::TurnAccepted {
                attempt,
                accepted_at: now
                    + Duration::seconds(
                        case.draw(gs::integers::<i64>().min_value(-900).max_value(120)),
                    ),
            },
            2 => ScheduleRunEvent::StartRejected {
                attempt,
                reason: reason(case.draw(gs::integers::<u8>().max_value(3))),
            },
            3 => ScheduleRunEvent::RetryDue {
                mark: alarm.unwrap_or(now) + off_by,
                mac: mac(case.draw(gs::booleans())),
            },
            4 => ScheduleRunEvent::TurnFinished,
            5 => ScheduleRunEvent::TurnFailed {
                reason: RunFailureSummary::try_from("the turn failed".to_owned()).unwrap(),
            },
            _ => ScheduleRunEvent::TimeoutDue {
                at: alarm.unwrap_or(now) + off_by,
            },
        };
        let before = run.clone();
        let stale_report = match (&event, &before.state) {
            (
                ScheduleRunEvent::TurnAccepted {
                    attempt: reported, ..
                }
                | ScheduleRunEvent::StartRejected {
                    attempt: reported, ..
                },
                ScheduleRunState::Starting { attempt: waiting },
            ) => reported != waiting,
            _ => false,
        };
        let reported_acceptance = if let ScheduleRunEvent::TurnAccepted { accepted_at, .. } = event
        {
            Some(accepted_at)
        } else {
            None
        };
        let timeout_alarm = matches!(event, ScheduleRunEvent::TimeoutDue { .. });
        let (next, effects) =
            match checked_step::<ScheduleRunMachine>(&before, event, now, step * 4) {
                Ok(moved) => moved,
                Err(refusal) => {
                    if before.is_terminal() {
                        assert!(
                            matches!(refusal, TransitionError::NotAllowed { .. }),
                            "an ended run takes no event: {refusal:?}"
                        );
                    }
                    continue;
                }
            };
        assert!(!before.is_terminal(), "an ended run never moves");
        assert!(!stale_report, "a report for another try changes nothing");
        assert_eq!(next.run_id, frozen.run_id);
        assert_eq!(next.schedule_id, frozen.schedule_id);
        assert_eq!(next.target, frozen.target);
        assert_eq!(next.due_at, frozen.due_at);
        assert_eq!(
            next.instruction_text, frozen.instruction_text,
            "frozen text"
        );
        assert_eq!(
            next.effective_timeout, frozen.effective_timeout,
            "frozen timeout"
        );
        assert!(
            next.retry_count >= before.retry_count,
            "retries only add up"
        );
        let retry_window_end = frozen.due_at + Duration::seconds(RETRY_WINDOW_SECONDS);
        let takeup_deadline = retry_window_end + RETRY_TAKEUP_GRACE;
        assert_eq!(retry_takeup_deadline(frozen.due_at), Some(takeup_deadline));
        if let ScheduleRunState::Retrying {
            retries_used,
            next_retry_at,
            ..
        } = next.state
        {
            assert!(
                next_retry_at <= retry_window_end,
                "no retry after the run's mark plus fifteen minutes: {next_retry_at}"
            );
            assert_eq!(
                next_retry_at,
                frozen.due_at + Duration::minutes(5 * i64::from(retries_used.get())),
                "a retry is the one its mark stands for"
            );
        }
        if let ScheduleRunState::Running {
            started_at,
            timeout_at,
        } = next.state
        {
            assert_eq!(
                timeout_at,
                started_at + frozen.effective_timeout.duration(),
                "the timeout counts from acceptance, whatever the wait to start"
            );
            if let Some(accepted_at) = reported_acceptance {
                assert_eq!(
                    started_at,
                    accepted_at.clamp(frozen.due_at, now),
                    "the run starts when the Mac accepted, clamped into its mark and Central's now"
                );
            }
        }
        if matches!(next.state, ScheduleRunState::TimedOut { .. }) {
            assert!(
                timeout_alarm
                    || matches!(run.state, ScheduleRunState::Running { timeout_at, .. } if now >= timeout_at)
            );
            assert_eq!(
                effects,
                vec![ScheduleRunEffect::ClearSchedule],
                "a timed-out session is never stopped"
            );
        }
        for effect in &effects {
            if let ScheduleRunEffect::SendStartToMac(start) = effect {
                assert_eq!(start.instruction_text, frozen.instruction_text);
                assert!(
                    now <= takeup_deadline,
                    "no start is ever sent after the take-up deadline (mark + 15m50s): {now}"
                );
                sent.push(start.attempt);
            }
        }
        if let ScheduleRunState::Missed { missed_at, reason } = next.state {
            assert!(
                next_five_minute_mark(missed_at).unwrap() > retry_window_end,
                "missed only when no retry mark is left within fifteen minutes"
            );
            assert_ne!(reason, MissedReason::PreviousRunStillRunning);
        }
        run = next;
    }
    assert!(
        sent.len() <= 4,
        "the mark and three retries at most: {sent:?}"
    );
    assert!(
        sent.windows(2).all(|pair| pair[0] < pair[1]),
        "each try is sent once, in order: {sent:?}"
    );
}
