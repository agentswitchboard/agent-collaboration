use super::*;

fn codex_only(f: &Fixture, count: usize) {
    assert_eq!(f.traffic.snapshots.len(), count);
    assert!(
        f.traffic
            .snapshots
            .iter()
            .all(|s| s.harness == HarnessAccountKindWire::Codex)
    );
}

#[tokio::test]
async fn idle_hour_has_no_messages_refreshes_or_timers() {
    let mut f = Fixture::idle_start().await;
    let before = f.refreshes();
    f.advance(3600);
    tokio::task::yield_now().await;
    f.pump();
    assert_eq!(f.passes(), 2);
    assert_eq!(f.refreshes(), before);
    assert_eq!(f.traffic.keys, 0);
    assert!(f.traffic.snapshots.is_empty() && f.traffic.reports.is_empty());
    assert!(f.clock.active_waits().is_empty());
    f.stop().await;
}

#[tokio::test]
async fn many_usage_events_wait_for_one_five_minute_check_then_go_idle() {
    let mut f = Fixture::idle_start().await;
    let start = f.clock.monotonic_now();
    f.readings().reset = Some(f.account.0.now() + 18_000_000);
    for used in 1..=60 {
        f.readings().used = used;
        f.event().await;
        codex_only(&f, 0);
    }
    assert_eq!(f.refreshes(), 5);
    f.fire(start + Duration::from_secs(300)).await;
    codex_only(&f, 1);
    assert_eq!(
        f.traffic
            .snapshots
            .first()
            .expect("usage")
            .profiles
            .first()
            .expect("Codex")
            .windows
            .first()
            .expect("window")
            .remaining_bps,
        4000
    );
    assert_eq!(f.refreshes(), 10);
    f.fire(start + Duration::from_secs(600)).await;
    codex_only(&f, 1);
    assert_eq!(f.refreshes(), 15);
    assert!(f.clock.active_waits().is_empty());
    f.stop().await;
}

#[tokio::test]
async fn unused_codex_reset_moving_on_each_read_does_not_rearm() {
    let mut f = Fixture::idle_start().await;
    let start = f.clock.monotonic_now();
    f.event().await;
    f.fire(start + Duration::from_secs(300)).await;
    codex_only(&f, 0);
    assert_eq!(f.refreshes(), 10);
    assert!(f.clock.active_waits().is_empty());
    f.stop().await;
}

#[tokio::test]
async fn blocked_codex_reset_drifting_one_second_per_read_leaves_only_the_reset_armed() {
    let mut f = Fixture::idle_start().await;
    let start = f.clock.monotonic_now();
    let first_reset = f.account.0.now() + 3_599_000;
    f.readings().used = 100;
    f.readings().reset = Some(first_reset);
    f.event().await;
    codex_only(&f, 1);
    assert_eq!(
        f.traffic
            .snapshots
            .first()
            .expect("blocked")
            .exhaustion
            .blocked_count,
        1
    );

    f.readings().reset = Some(first_reset + 1_000);
    f.event().await;
    codex_only(&f, 1);
    f.readings().reset = Some(first_reset + 2_000);
    f.fire(start + Duration::from_secs(300)).await;
    codex_only(&f, 1);
    assert_eq!(f.refreshes(), 10);
    let reset = start + Duration::from_secs(3_601);
    f.drive_until(|f| f.clock.has_not_due_check_now(reset))
        .await;
    assert_eq!(f.clock.active_waits().len(), 1);
    f.stop().await;
}

#[tokio::test]
async fn sign_out_policy_and_exhaustion_do_not_wait_for_the_usage_check() {
    let mut f = Fixture::idle_start().await;
    f.readings().signed_out = true;
    f.event().await;
    codex_only(&f, 1);
    assert_eq!(
        f.traffic
            .snapshots
            .last()
            .expect("sign-out")
            .profiles
            .first()
            .expect("profile")
            .principal_state,
        PrincipalHealthStateWire::SignedOut
    );
    f.readings().floor = Some(250);
    f.event().await;
    codex_only(&f, 2);
    assert_eq!(
        f.traffic
            .snapshots
            .last()
            .expect("floor")
            .profiles
            .first()
            .expect("profile")
            .weekly_quota_floor_bps,
        Some(250)
    );
    f.readings().signed_out = false;
    f.readings().used = 100;
    f.readings().reset = Some(f.account.0.now() + 60_000);
    f.event().await;
    codex_only(&f, 3);
    assert_eq!(f.refreshes(), 5);
    assert_eq!(
        f.traffic
            .snapshots
            .last()
            .expect("exhausted")
            .exhaustion
            .usable_count,
        0
    );
    f.fire(f.clock.monotonic_now() + Duration::from_secs(58))
        .await;
    codex_only(&f, 4);
    assert_eq!(
        f.traffic
            .snapshots
            .last()
            .expect("recovered")
            .exhaustion
            .usable_count,
        1
    );
    assert_eq!(f.refreshes(), 10);
    f.stop().await;
}

#[tokio::test]
async fn unchanged_reconnect_registers_only_the_key_and_a_new_router_run_sends_five() {
    let mut f = Fixture::idle_start().await;
    f.disconnect().await;
    f.advance(90);
    f.reconnect(false).await;
    assert_eq!(f.traffic.keys, 1);
    codex_only(&f, 0);
    assert_eq!(f.refreshes(), 5);
    f.disconnect().await;
    f.readings().signed_out = true;
    f.account.changed();
    f.reconnect(false).await;
    assert_eq!(f.traffic.keys, 2);
    codex_only(&f, 1);
    f.traffic = Traffic::default();
    f.disconnect().await;
    f.reconnect(true).await;
    assert_eq!((f.traffic.keys, f.traffic.snapshots.len()), (1, 5));
    assert!(
        f.traffic
            .snapshots
            .iter()
            .all(|s| s.router_run_id == f.registration.target.router_run_id)
    );
    f.stop().await;
}

#[tokio::test]
async fn reconnect_preserves_the_original_usage_deadline() {
    let mut f = Fixture::idle_start().await;
    let first = f.clock.monotonic_now();
    f.readings().used = 25;
    f.readings().reset = Some(f.account.0.now() + 3_600_000);
    f.event().await;
    f.disconnect().await;
    f.advance(100);
    f.reconnect(false).await;
    codex_only(&f, 0);
    f.fire(first + Duration::from_secs(300)).await;
    codex_only(&f, 1);
    f.stop().await;
}

#[tokio::test]
async fn dropped_answer_does_not_advance_the_accepted_snapshot() {
    let mut f = Fixture::idle_start().await;
    f.traffic.drop_reply = true;
    f.readings().floor = Some(400);
    f.account.changed();
    let due = f.clock.monotonic_now() + Duration::from_secs(2);
    f.drive_until(|f| f.clock.has_not_due_check_now(due)).await;
    f.advance(2);
    f.drive_until(|f| !f.traffic.drop_reply).await;
    codex_only(&f, 1);
    f.advance(20);
    f.fire(f.clock.monotonic_now() + Duration::from_secs(1))
        .await;
    assert_eq!(f.traffic.keys, 0);
    codex_only(&f, 2);
    let [first, retry] = f.traffic.snapshots.as_slice() else {
        panic!("two attempts")
    };
    assert_ne!(first.snapshot_revision, retry.snapshot_revision);
    assert!(!crate::wire_mapping::state_changed(first, retry));
    assert_eq!(
        retry
            .profiles
            .first()
            .expect("Codex")
            .weekly_quota_floor_bps,
        Some(400)
    );
    f.disconnect().await;
    f.reconnect(false).await;
    codex_only(&f, 2);
    f.stop().await;
}

#[tokio::test]
async fn reset_due_while_offline_is_checked_on_reconnect() {
    let mut f = Fixture::idle_start().await;
    f.readings().used = 100;
    f.readings().reset = Some(f.account.0.now() + 60_000);
    f.event().await;
    codex_only(&f, 1);
    f.disconnect().await;
    f.advance(60);
    f.reconnect(false).await;
    f.drive_until(|f| f.passes() >= 5).await;
    codex_only(&f, 2);
    assert_eq!(
        f.traffic
            .snapshots
            .last()
            .expect("recovered")
            .exhaustion
            .usable_count,
        1
    );
    assert_eq!(f.refreshes(), 10);
    f.stop().await;
}

#[tokio::test]
async fn a_policy_event_is_published_while_a_quota_read_is_stalled() {
    let mut f = Fixture::idle_start().await;
    let first = f.clock.monotonic_now();
    f.event().await;
    f.controls
        .snapshots
        .hold_refresh
        .store(true, Ordering::SeqCst);
    f.drive_until(|f| {
        f.clock
            .has_not_due_check_now(first + Duration::from_secs(300))
    })
    .await;
    f.advance(298);
    f.drive_until(|f| !f.controls.snapshots.hold_refresh.load(Ordering::SeqCst))
        .await;
    f.drive_until(|f| f.refreshes() == 9).await;
    f.readings().floor = Some(600);
    f.event().await;
    codex_only(&f, 1);
    assert_eq!(f.refreshes(), 9);
    assert_eq!(
        f.traffic
            .snapshots
            .first()
            .expect("policy")
            .profiles
            .first()
            .expect("Codex")
            .weekly_quota_floor_bps,
        Some(600)
    );
    f.controls.snapshots.release_refresh.notify_one();
    f.drive_until(|f| f.passes() >= 5).await;
    assert_eq!(f.refreshes(), 10);
    codex_only(&f, 1);
    f.stop().await;
}

#[tokio::test]
async fn silent_central_gets_five_snapshot_attempts_then_one_current_snapshot_on_evidence() {
    for event in ["incoming", "reconnect", "change", "reverted"] {
        let mut f = Fixture::idle_start().await;
        f.readings().floor = Some(400);
        let due = f.clock.monotonic_now() + Duration::from_secs(2);
        f.account.changed();
        f.drive_until(|f| f.clock.has_not_due_check_now(due)).await;
        f.advance(2);
        for attempt in 1..=5 {
            f.traffic.drop_reply = true;
            f.drive_until(|f| f.traffic.snapshots.len() == attempt)
                .await;
            let passes = f.passes();
            f.advance(20);
            f.drive_until(|f| f.passes() > passes).await;
            if attempt < 5 {
                let pause = 1u64 << (attempt - 1);
                let retry = f.clock.monotonic_now() + Duration::from_secs(pause);
                f.drive_until(|f| f.clock.has_not_due_check_now(retry))
                    .await;
                f.advance(pause);
            }
        }
        let passes = f.passes();
        f.advance(3600);
        f.drive_until(|f| f.passes() > passes).await;
        codex_only(&f, 5);
        assert!(
            f.account
                .reporter_fault(None)
                .unwrap()
                .contains("deadline expired")
        );
        assert!(
            f.account
                .reporter_fault(None)
                .unwrap()
                .contains("circuit open")
        );
        assert!(f.clock.active_waits().is_empty());
        let newest = (event != "reverted").then_some(600);
        f.readings().floor = newest;
        let before = f.passes();
        match event {
            "incoming" => f.lane.incoming_work_for_test(),
            "reconnect" => {
                f.disconnect().await;
                f.reconnect(false).await;
            }
            _ => f.event().await,
        }
        f.drive_until(|f| f.traffic.snapshots.len() == 6 && f.passes() > before)
            .await;
        codex_only(&f, 6);
        assert_eq!(f.account.reporter_fault(None), None);
        assert_eq!(
            f.traffic
                .snapshots
                .last()
                .expect("newest")
                .profiles
                .first()
                .expect("profile")
                .weekly_quota_floor_bps,
            newest
        );
        f.disconnect().await;
        f.reconnect(false).await;
        codex_only(&f, 6);
        f.stop().await;
    }
}
