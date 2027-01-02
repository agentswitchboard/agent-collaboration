use super::*;
use futures_util::FutureExt as _;
use router_clock::{ClockNow as _, ManualClock};

#[test]
fn each_failure_needs_fresh_health_after_its_own_distance() {
    let clock = ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap());
    let registry = OwedWork::default();
    let slot = registry.slot();
    for distance in [5, 30, 60, 120, 300, 300, 300] {
        slot.mark_owed("first", clock.monotonic_now());
        clock.advance(Duration::from_secs(distance - 1)).unwrap();
        registry.healthy(clock.monotonic_now());
        clock.advance(Duration::from_secs(1)).unwrap();
        assert!(slot.wait_due().now_or_never().is_none());
        slot.mark_owed("later", clock.monotonic_now());
        registry.healthy(clock.monotonic_now());
        assert_eq!(slot.wait_due().now_or_never(), Some(vec!["first"]));
        registry.healthy(clock.monotonic_now());
        assert!(slot.wait_due().now_or_never().is_none());
        slot.clear_owed(&"later");
    }
    slot.mark_owed("first", clock.monotonic_now());
    registry.reconnected();
    assert_eq!(slot.wait_due().now_or_never(), Some(vec!["first"]));
    slot.mark_owed("first", clock.monotonic_now());
    clock.advance(Duration::from_secs(5)).unwrap();
    registry.healthy(clock.monotonic_now());
    assert_eq!(slot.wait_due().now_or_never(), Some(vec!["first"]));
    slot.clear_all();
    for _ in 0..4320 {
        clock.advance(Duration::from_secs(20)).unwrap();
        registry.healthy(clock.monotonic_now());
        assert!(slot.wait_due().now_or_never().is_none());
    }
    assert!(lock(&registry.0).is_empty());
}

#[tokio::test]
async fn a_day_on_one_registered_socket_sends_only_heartbeats() {
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let mut link = crate::link_driver::simulated_link::SimulatedLink::start(
        clock.clone(),
        crate::lease_source::WorkLinkEnrollment {
            organization_id: "019f0000-0000-7000-8000-000000000006"
                .to_owned()
                .try_into()
                .unwrap(),
            machine_id: "019f0000-0000-7000-8000-000000000007".parse().unwrap(),
            enrollment_id: "019f0000-0000-7000-8000-000000000008"
                .to_owned()
                .try_into()
                .unwrap(),
        },
    )
    .await
    .unwrap();
    let empty = link.calls().owed_work_slot::<()>();
    for _ in 0..4320 {
        clock.advance(Duration::from_secs(20)).unwrap();
        link.heartbeat().await.unwrap();
        assert!(empty.wait_due().now_or_never().is_none());
    }
    assert_eq!(
        clock.monotonic_now(),
        ClockInstant::ZERO.after(Duration::from_secs(86400))
    );
}
