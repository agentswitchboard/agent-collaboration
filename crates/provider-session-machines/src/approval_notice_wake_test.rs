//! Unit tests for `WakingNotices` (T-0257 Proof #7 & Change 3 UTC expiry). Generated property
//! tests live in `generated_notice_wake_test.rs`.

use std::time::Duration;

use super::{
    WAKE_BACKOFF_SCHEDULE, WAKE_EXPIRY_WINDOW, WakeAction, WakeClockReading, WakeKeep,
    WakeKeepOutcome, WakeLoadEnd, WakePhase, WakeStep, WakeUtcMillis, WakingNotices,
    wake_backoff_for_attempt,
};
use crate::{
    approval_notice_queue::{BusyNotices, MAX_BUSY_NOTICES, Retained},
    monotonic_instant::MonotonicInstant,
};

pub(super) const BASE_UTC_MS: i64 = 1_800_000_000_000;

pub(super) fn mono(secs: u64) -> MonotonicInstant {
    MonotonicInstant::from_elapsed(Duration::from_secs(secs))
}

pub(super) fn utc(secs: u64) -> WakeUtcMillis {
    WakeUtcMillis::from_millis(BASE_UTC_MS).after(Duration::from_secs(secs))
}

pub(super) fn reading(mono_secs: u64, utc_secs: u64) -> WakeClockReading {
    WakeClockReading {
        monotonic: mono(mono_secs),
        utc: utc(utc_secs),
    }
}

pub(super) fn t(secs: u64) -> WakeClockReading {
    reading(secs, secs)
}

#[test]
fn backoff_follows_15s_30s_1m_2m_4m_then_5m_and_stops_at_one_hour() {
    let mut wakes = WakingNotices::<u8, u16>::default();
    assert_eq!(
        wakes.keep(&1, 10, t(0)),
        WakeKeepOutcome {
            keep: WakeKeep::StartWake { attempt: 1 },
            expired: None,
        }
    );
    assert_eq!(WAKE_BACKOFF_SCHEDULE.len(), 6);
    assert_eq!(wake_backoff_for_attempt(0), Duration::from_secs(15));
    assert_eq!(wake_backoff_for_attempt(50), Duration::from_secs(300));

    let expected_delays = [15, 30, 60, 120, 240, 300, 300];
    let mut now = 0_u64;
    for (index, &delay) in expected_delays.iter().enumerate() {
        let attempt = u32::try_from(index + 1).unwrap();
        let wait = WakeStep {
            action: WakeAction::Wait {
                until: mono(now + delay),
                attempt,
            },
            expired: None,
        };
        assert_eq!(
            wakes.on_load_ended(&1, attempt, WakeLoadEnd::FailedForNow, t(now)),
            wait
        );
        assert_eq!(wakes.on_time_reached(&1, t(now + delay - 1)), wait);
        now += delay;
        assert_eq!(
            wakes.on_time_reached(&1, t(now)),
            WakeStep {
                action: WakeAction::Load {
                    attempt: attempt + 1
                },
                expired: None,
            }
        );
    }

    let mut attempt = u32::try_from(expected_delays.len() + 1).unwrap();
    loop {
        match wakes
            .on_load_ended(&1, attempt, WakeLoadEnd::FailedForNow, t(now))
            .action
        {
            WakeAction::Wait { until, .. } => {
                now = until.elapsed().as_secs();
                match wakes.on_time_reached(&1, t(now)).action {
                    WakeAction::Load { attempt: next } => attempt = next,
                    WakeAction::Expired(batch) => {
                        assert_eq!(now, WAKE_EXPIRY_WINDOW.as_secs());
                        assert_eq!(batch.ids(), &[10]);
                        assert!(!batch.overflowed());
                        break;
                    }
                    other @ (WakeAction::Wait { .. }
                    | WakeAction::HandOver(_)
                    | WakeAction::GiveUp(_)
                    | WakeAction::Done) => panic!("unexpected action at {now}s: {other:?}"),
                }
            }
            WakeAction::Expired(batch) => {
                assert_eq!(batch.ids(), &[10]);
                break;
            }
            other @ (WakeAction::Load { .. }
            | WakeAction::HandOver(_)
            | WakeAction::GiveUp(_)
            | WakeAction::Done) => panic!("unexpected action: {other:?}"),
        }
    }
    assert!(!wakes.is_active(&1));
}

#[test]
fn duplicate_keeps_neither_wake_early_nor_extend_the_one_hour_window() {
    let mut wakes = WakingNotices::<u8, u16>::default();
    assert_eq!(
        wakes.keep(&1, 10, t(0)).keep,
        WakeKeep::StartWake { attempt: 1 }
    );
    let _ = wakes.on_load_ended(&1, 1, WakeLoadEnd::FailedForNow, t(0));
    assert_eq!(wakes.keep(&1, 10, t(10)).keep, WakeKeep::Duplicate);
    assert_eq!(
        wakes.phase(&1),
        Some(WakePhase::Waiting {
            until: mono(15),
            attempt: 1,
        })
    );
    let WakeAction::Expired(batch) = wakes.on_time_reached(&1, t(3600)).action else {
        panic!("expected expiry at 3600s");
    };
    assert_eq!(batch.ids(), &[10]);
}

#[test]
fn each_request_keeps_its_own_utc_hour_and_a_later_request_never_extends_an_older_one() {
    let mut wakes = WakingNotices::<u8, u16>::default();
    assert_eq!(
        wakes.keep(&1, 10, t(0)).keep,
        WakeKeep::StartWake { attempt: 1 }
    );
    let _ = wakes.on_load_ended(&1, 1, WakeLoadEnd::FailedForNow, t(0));
    // Request 11 arrives at 59m (3540s): wakes immediately, but request 10 still expires at 3600s.
    assert_eq!(
        wakes.keep(&1, 11, t(3540)),
        WakeKeepOutcome {
            keep: WakeKeep::WakeNow { attempt: 2 },
            expired: None,
        }
    );
    // Load completes at 61m (3660s): request 10 crossed its hour and is logged as expired;
    // ONLY request 11 is handed over to the Lead.
    let step = wakes.on_load_ended(&1, 2, WakeLoadEnd::Loaded, t(3660));
    assert_eq!(step.expired.as_ref().map(|b| b.ids()), Some(&[10][..]));
    let WakeAction::HandOver(batch) = step.action else {
        panic!("expected handover of fresh request 11: {step:?}");
    };
    assert_eq!(batch.ids(), &[11]);
    assert!(!wakes.is_active(&1));
}

#[test]
fn overnight_utc_sleep_expires_request_without_loading_even_when_monotonic_moved_15s() {
    let mut wakes = WakingNotices::<u8, u16>::default();
    assert_eq!(
        wakes.keep(&1, 10, reading(0, 0)).keep,
        WakeKeep::StartWake { attempt: 1 }
    );
    let _ = wakes.on_load_ended(&1, 1, WakeLoadEnd::FailedForNow, reading(0, 0));
    // Monotonic moved only 15s (the backoff pause), while UTC jumped 8 hours overnight.
    let step = wakes.on_time_reached(&1, reading(15, 8 * 3600));
    let WakeAction::Expired(batch) = step.action else {
        panic!("expected overnight expiry without loading: {step:?}");
    };
    assert_eq!(batch.ids(), &[10]);
    assert!(!wakes.is_active(&1));
}

#[test]
fn live_elsewhere_removes_settled_ids_and_gives_up_remaining_when_fallback_nudged() {
    let mut wakes = WakingNotices::<u8, u16>::default();
    assert_eq!(
        wakes.keep(&1, 1, t(0)).keep,
        WakeKeep::StartWake { attempt: 1 }
    );
    assert_eq!(wakes.keep(&1, 2, t(0)).keep, WakeKeep::JoinedLoading);
    assert_eq!(wakes.keep(&1, 3, t(0)).keep, WakeKeep::JoinedLoading);

    // Ids 1 and 3 settled on an awake tier; id 2 returned NotHere and waits for retry.
    assert_eq!(
        wakes
            .on_load_ended(
                &1,
                1,
                WakeLoadEnd::LiveElsewhere {
                    settled: vec![1, 3],
                    give_up_remaining: false,
                },
                t(1),
            )
            .action,
        WakeAction::Wait {
            until: mono(16),
            attempt: 1,
        }
    );
    assert_eq!(wakes.batch_ids(&1), vec![2]);

    // On retry, unwritable terminal with Rex enabled -> give up remaining immediately.
    assert_eq!(
        wakes.on_time_reached(&1, t(16)).action,
        WakeAction::Load { attempt: 2 }
    );
    let WakeAction::GiveUp(batch) = wakes
        .on_load_ended(
            &1,
            2,
            WakeLoadEnd::LiveElsewhere {
                settled: Vec::new(),
                give_up_remaining: true,
            },
            t(16),
        )
        .action
    else {
        panic!("expected immediate GiveUp for unwritable terminal fallback");
    };
    assert_eq!(batch.ids(), &[2]);
    assert!(!wakes.is_active(&1));
}

#[test]
fn retain_batch_preserves_order_overflow_and_run_fencing() {
    let mut wakes = WakingNotices::<u8, u16>::default();
    for id in 1..=70_u16 {
        let _ = wakes.keep(&1, id, t(0));
    }
    let WakeAction::HandOver(batch) = wakes.on_load_ended(&1, 1, WakeLoadEnd::Loaded, t(1)).action
    else {
        panic!("expected handover");
    };
    assert_eq!(batch.ids().len(), MAX_BUSY_NOTICES);
    assert!(batch.overflowed());

    let mut busy = BusyNotices::<u8, u16, u16>::default();
    assert_eq!(busy.retain(&1, 2, 99), Retained::StartedQueue);
    assert_eq!(busy.retain_batch(&1, 1, batch.clone()), Retained::Stale);
    assert_eq!(busy.retain_batch(&1, 2, batch), Retained::Joined);
    let drained = busy.take(&1, 2).unwrap();
    assert_eq!(drained.ids().len(), MAX_BUSY_NOTICES);
    assert_eq!(drained.ids()[0], 1);
    assert!(drained.overflowed());
}

#[path = "generated_notice_wake_test.rs"]
mod generated_notice_wake_test;
