//! Unit tests for `WakingNotices` (T-0257 Proof #7). Generated property tests live in
//! `generated_notice_wake_test.rs`.

use std::time::Duration;

use super::{
    WAKE_BACKOFF_SCHEDULE, WAKE_EXPIRY_WINDOW, WakeAction, WakeKeep, WakeLoadEnd, WakePhase,
    WakingNotices, wake_backoff_for_attempt,
};
use crate::{
    approval_notice_queue::{BusyNotices, MAX_BUSY_NOTICES, Retained},
    monotonic_instant::MonotonicInstant,
};

fn t(secs: u64) -> MonotonicInstant {
    MonotonicInstant::from_elapsed(Duration::from_secs(secs))
}

#[test]
fn backoff_follows_15s_30s_1m_2m_4m_then_5m_and_stops_at_one_hour() {
    let mut wakes = WakingNotices::<u8, u16>::default();
    assert_eq!(wakes.keep(&1, 10, t(0)), WakeKeep::StartWake { attempt: 1 });
    assert_eq!(WAKE_BACKOFF_SCHEDULE.len(), 6);
    assert_eq!(wake_backoff_for_attempt(0), Duration::from_secs(15));
    assert_eq!(wake_backoff_for_attempt(50), Duration::from_secs(300));

    let expected_delays = [15, 30, 60, 120, 240, 300, 300];
    let mut now = 0_u64;
    for (index, &delay) in expected_delays.iter().enumerate() {
        let attempt = u32::try_from(index + 1).unwrap();
        let wait = WakeAction::Wait {
            until: t(now + delay),
            attempt,
        };
        assert_eq!(
            wakes.on_load_ended(&1, attempt, WakeLoadEnd::FailedForNow, t(now)),
            wait
        );
        assert_eq!(wakes.on_time_reached(&1, t(now + delay - 1)), wait);
        now += delay;
        assert_eq!(
            wakes.on_time_reached(&1, t(now)),
            WakeAction::Load {
                attempt: attempt + 1
            }
        );
    }

    let mut attempt = u32::try_from(expected_delays.len() + 1).unwrap();
    loop {
        match wakes.on_load_ended(&1, attempt, WakeLoadEnd::FailedForNow, t(now)) {
            WakeAction::Wait { until, .. } => {
                now = until.elapsed().as_secs();
                match wakes.on_time_reached(&1, t(now)) {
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
    assert_eq!(wakes.keep(&1, 10, t(0)), WakeKeep::StartWake { attempt: 1 });
    let wait = WakeAction::Wait {
        until: t(15),
        attempt: 1,
    };
    assert_eq!(
        wakes.on_load_ended(&1, 1, WakeLoadEnd::FailedForNow, t(0)),
        wait
    );
    // Offering id 10 again while waiting changes nothing.
    assert_eq!(wakes.keep(&1, 10, t(10)), WakeKeep::Duplicate);
    assert_eq!(
        wakes.phase(&1),
        Some(WakePhase::Waiting {
            until: t(15),
            attempt: 1
        })
    );
    let WakeAction::Expired(batch) = wakes.on_time_reached(&1, t(3600)) else {
        panic!("expected expiry at 3600s");
    };
    assert_eq!(batch.ids(), &[10]);
}

#[test]
fn new_notice_while_waiting_wakes_immediately_and_refreshes_the_hour() {
    let mut wakes = WakingNotices::<u8, u16>::default();
    assert_eq!(wakes.keep(&1, 10, t(0)), WakeKeep::StartWake { attempt: 1 });
    let _ = wakes.on_load_ended(&1, 1, WakeLoadEnd::FailedForNow, t(0));
    assert_eq!(wakes.keep(&1, 11, t(5)), WakeKeep::WakeNow { attempt: 2 });
    assert_eq!(wakes.phase(&1), Some(WakePhase::Loading { attempt: 2 }));
    assert_eq!(
        wakes.on_time_reached(&1, t(5)),
        WakeAction::Load { attempt: 2 }
    );
    assert_eq!(
        wakes.on_load_ended(&1, 2, WakeLoadEnd::FailedForNow, t(5)),
        WakeAction::Wait {
            until: t(35),
            attempt: 2
        }
    );
    // At t=3600 (5s before an hour after id 11), still loads; at t=3605, expires.
    assert_eq!(
        wakes.on_time_reached(&1, t(3600)),
        WakeAction::Load { attempt: 3 }
    );
    let WakeAction::Expired(batch) = wakes.on_load_ended(&1, 3, WakeLoadEnd::FailedForNow, t(3605))
    else {
        panic!("expected expiry at 3605s");
    };
    assert_eq!(batch.ids(), &[10, 11]);
}

#[test]
fn live_elsewhere_removes_settled_ids_and_keeps_only_unsettled_for_retry() {
    let mut wakes = WakingNotices::<u8, u16>::default();
    assert_eq!(wakes.keep(&1, 1, t(0)), WakeKeep::StartWake { attempt: 1 });
    assert_eq!(wakes.keep(&1, 2, t(0)), WakeKeep::JoinedLoading);
    assert_eq!(wakes.keep(&1, 3, t(0)), WakeKeep::JoinedLoading);

    // Ids 1 and 3 settled on an awake tier; id 2 returned NotHere and waits for retry.
    assert_eq!(
        wakes.on_load_ended(
            &1,
            1,
            WakeLoadEnd::LiveElsewhere {
                settled: vec![1, 3]
            },
            t(1),
        ),
        WakeAction::Wait {
            until: t(16),
            attempt: 1,
        }
    );
    assert_eq!(wakes.batch_ids(&1), vec![2]);

    // On retry, id 2 settles too -> Done and entry removed.
    assert_eq!(
        wakes.on_time_reached(&1, t(16)),
        WakeAction::Load { attempt: 2 }
    );
    assert_eq!(
        wakes.on_load_ended(
            &1,
            2,
            WakeLoadEnd::LiveElsewhere { settled: vec![2] },
            t(16)
        ),
        WakeAction::Done
    );
    assert!(!wakes.is_active(&1));
}

#[test]
fn retain_batch_preserves_order_overflow_and_run_fencing() {
    let mut wakes = WakingNotices::<u8, u16>::default();
    for id in 1..=70_u16 {
        let _ = wakes.keep(&1, id, t(0));
    }
    let WakeAction::HandOver(batch) = wakes.on_load_ended(&1, 1, WakeLoadEnd::Loaded, t(1)) else {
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
