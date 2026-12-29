use super::*;
use router_clock::{ManualClock, RuntimeClock};

#[test]
fn duplicate_arm_never_adds_time_and_clearing_or_retiring_cancels_expiry() {
    let clock =
        ManualClock::new(approval_request_protocol::CentralTime::from_timestamp_millis(0).unwrap());
    let run: RouterRunId = "019f0000-0000-7000-8000-000000000001".parse().unwrap();
    let other: RouterRunId = "019f0000-0000-7000-8000-000000000002".parse().unwrap();
    let lease: ApprovalGrantLeaseId = "019f0000-0000-7000-8000-000000000003".parse().unwrap();
    let mut timers = ApprovalLeaseCountdowns::default();
    assert!(timers.arm(lease.clone(), run.clone(), clock.monotonic_now(), 1000));
    clock.advance(Duration::from_millis(999)).unwrap();
    assert!(timers.arm(lease.clone(), run.clone(), clock.monotonic_now(), 1000));
    timers.clear(lease.clone(), other.clone());
    assert!(timers.take_due(clock.monotonic_now()).is_empty());
    clock.advance(Duration::from_millis(1)).unwrap();
    assert_eq!(
        timers.take_due(clock.monotonic_now()),
        [(lease.clone(), run.clone())]
    );
    assert!(timers.take_due(clock.monotonic_now()).is_empty());
    assert!(timers.arm(lease.clone(), run.clone(), clock.monotonic_now(), 1));
    timers.clear(lease.clone(), run.clone());
    assert_eq!(timers.next_deadline(), None);
    assert!(timers.arm(lease, run, clock.monotonic_now(), 1));
    timers.retain_run(&other);
    assert_eq!(timers.next_deadline(), None);
}

#[test]
fn forty_concurrent_countdowns_expire_once_on_the_same_run() {
    let clock = ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap());
    let run: RouterRunId = "019f0000-0000-7000-8000-000000000001".parse().unwrap();
    let mut timers = ApprovalLeaseCountdowns::default();
    let mut expected = Vec::new();
    for number in 2..=41 {
        let lease: ApprovalGrantLeaseId = format!("019f0000-0000-7000-8000-{number:012x}")
            .parse()
            .unwrap();
        assert!(timers.arm(lease.clone(), run.clone(), clock.monotonic_now(), 1000));
        expected.push((lease, run.clone()));
    }
    clock.advance(Duration::from_millis(999)).unwrap();
    assert!(timers.take_due(clock.monotonic_now()).is_empty());
    clock.advance(Duration::from_millis(1)).unwrap();
    assert_eq!(timers.take_due(clock.monotonic_now()), expected);
    assert_eq!(timers.next_deadline(), None);
    assert!(timers.take_due(clock.monotonic_now()).is_empty());
}
