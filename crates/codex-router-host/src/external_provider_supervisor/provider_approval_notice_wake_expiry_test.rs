//! Unit tests for Change 3 Findings 2 & 3 on `ManualClock`:
//! - Overnight UTC sleep counts toward the 1-hour expiry even when monotonic only moved 15 s.
//! - Each request keeps its own UTC hour (a later request at 59 m never extends an older one).
//! - Unwritable terminal with Rex enabled during `LiveElsewhere` sends the fallback nudge at
//!   once, logs a warning naming the request ids, and ends the wake.

use std::{sync::Arc, time::Duration};

use router_clock::RuntimeClock;
use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery;
use tracing_subscriber::layer::SubscriberExt;

use super::{
    AwakeTierOfferOutcome, CapturedWarnings, TerminalPreLoadCheck, WakeRig, WakeSessionLoad,
    WakeStartMode, central_session, req, settle_turns, setup_wake_rig, wait_for_active_wait_since,
};

#[tokio::test]
async fn overnight_utc_sleep_expires_without_loading_even_after_only_15s_monotonic() {
    let warnings = CapturedWarnings::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(warnings.clone()));

    let rig = setup_wake_rig().await;
    rig.wake.set_default_load(WakeSessionLoad::FailedForNow);

    let request = req(51);
    let start = rig.clock.monotonic_now();
    let cp = rig.clock.wait_checkpoint();
    assert_eq!(
        rig.port
            .wake_if_managed(central_session(), request.clone(), WakeStartMode::LoadNow)
            .await,
        ApprovalNoticeDelivery::Kept
    );
    rig.wake.wait_load_count(1).await;
    let wait =
        wait_for_active_wait_since(&rig.clock, cp, start.after(Duration::from_secs(15))).await;

    // Simulate an 8-hour Mac sleep: UTC jumps +8 hours while monotonic advances only 15 s.
    rig.clock
        .set_utc(rig.clock.utc_now() + chrono::Duration::hours(8));
    rig.clock.advance(Duration::from_secs(15)).unwrap();
    rig.clock.wait_until_dropped(wait.id).await;
    settle_turns().await;

    assert_eq!(
        rig.wake.load_count(),
        1,
        "expired request must not trigger a load after an overnight sleep"
    );
    let expired: Vec<_> = warnings
        .warnings()
        .into_iter()
        .filter(|line| line.contains("stopped after one hour"))
        .collect();
    assert_eq!(expired.len(), 1, "{expired:?}");
    assert!(expired[0].contains(request.as_str()), "{}", expired[0]);

    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn later_request_at_minute_59_does_not_extend_earlier_requests_utc_hour() {
    let warnings = CapturedWarnings::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(warnings.clone()));

    let rig = setup_wake_rig().await;
    let (entered, release) = rig.wake.hold_next_load();
    rig.wake.push_loads([
        WakeSessionLoad::FailedForNow,
        WakeSessionLoad::GoneForGood("done"),
    ]);

    let first = req(61);
    let second = req(62);
    assert_eq!(
        rig.port
            .wake_if_managed(central_session(), first.clone(), WakeStartMode::LoadNow)
            .await,
        ApprovalNoticeDelivery::Kept
    );
    entered.notified().await;
    let start = rig.clock.monotonic_now();
    let cp = rig.clock.wait_checkpoint();
    release.notify_one();
    let _ = wait_for_active_wait_since(&rig.clock, cp, start.after(Duration::from_secs(15))).await;

    // Jump UTC to 59 minutes (monotonic +10 s so still parked on the 15 s wait), then offer
    // a second request which wakes attempt 2 immediately.
    let (entered2, release2) = rig.wake.hold_next_load();
    rig.clock
        .set_utc(rig.clock.utc_now() + chrono::Duration::minutes(59));
    assert_eq!(
        rig.port
            .wake_if_managed(central_session(), second.clone(), WakeStartMode::LoadNow)
            .await,
        ApprovalNoticeDelivery::Kept
    );
    entered2.notified().await;
    // While attempt 2 runs, UTC crosses minute 61: `first` is now > 1 h old, `second` is 2 m old.
    rig.clock
        .set_utc(rig.clock.utc_now() + chrono::Duration::minutes(2));
    release2.notify_one();
    settle_turns().await;

    let expired: Vec<_> = warnings
        .warnings()
        .into_iter()
        .filter(|line| line.contains("stopped after one hour"))
        .collect();
    assert_eq!(expired.len(), 1, "{expired:?}");
    assert!(expired[0].contains(first.as_str()), "{}", expired[0]);
    assert!(!expired[0].contains(second.as_str()), "{}", expired[0]);

    // Only `second` survived into GoneForGood's fallback nudge; `first` was expired and logged.
    let fallbacks = rig.wake.fallbacks.lock().unwrap().clone();
    assert_eq!(fallbacks, vec![vec![second]]);

    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn live_elsewhere_unwritable_terminal_with_rex_nudges_logs_and_stops_wake() {
    let warnings = CapturedWarnings::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(warnings.clone()));

    let rig = setup_wake_rig().await;
    let (entered, release) = rig.wake.hold_next_load();
    rig.wake.push_loads([WakeSessionLoad::LiveElsewhere]);
    rig.wake
        .push_tier_answers([AwakeTierOfferOutcome::FallbackNudge]);

    let r1 = req(71);
    let r2 = req(72);
    assert_eq!(
        rig.port
            .wake_if_managed(central_session(), r1.clone(), WakeStartMode::LoadNow)
            .await,
        ApprovalNoticeDelivery::Kept
    );
    entered.notified().await;
    assert_eq!(
        rig.port
            .wake_if_managed(central_session(), r2.clone(), WakeStartMode::LoadNow)
            .await,
        ApprovalNoticeDelivery::Kept
    );
    release.notify_one();
    settle_turns().await;

    assert_eq!(rig.wake.load_count(), 1);
    assert_eq!(
        *rig.wake.fallbacks.lock().unwrap(),
        vec![vec![r1.clone(), r2.clone()]]
    );
    let given_up: Vec<_> = warnings
        .warnings()
        .into_iter()
        .filter(|line| line.contains("approval wake given up"))
        .collect();
    assert_eq!(given_up.len(), 1, "{given_up:?}");
    assert!(given_up[0].contains(r1.as_str()), "{}", given_up[0]);
    assert!(given_up[0].contains(r2.as_str()), "{}", given_up[0]);

    // Advancing an hour triggers no further wake tries.
    rig.clock.advance(Duration::from_secs(3600)).unwrap();
    settle_turns().await;
    assert_eq!(rig.wake.load_count(), 1);

    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn transient_terminal_unreadable_waits_and_rechecks_terminal_before_loading() {
    let rig = setup_wake_rig().await;
    rig.wake.push_terminal_checks([
        TerminalPreLoadCheck::Unavailable,
        TerminalPreLoadCheck::Absent,
    ]);
    rig.wake
        .push_loads([WakeSessionLoad::GoneForGood("loaded_after_absent")]);

    let r = req(81);
    let start = rig.clock.monotonic_now();
    let cp1 = rig.clock.wait_checkpoint();
    assert_eq!(
        rig.port
            .wake_if_managed(
                central_session(),
                r.clone(),
                WakeStartMode::WaitAfterTransientLookup,
            )
            .await,
        ApprovalNoticeDelivery::Kept
    );
    // Initial start is parked on the 15 s pause without calling load_session or terminal yet.
    let _ = wait_for_active_wait_since(&rig.clock, cp1, start.after(Duration::from_secs(15))).await;
    assert_eq!(rig.wake.load_count(), 0);
    assert_eq!(rig.wake.terminal_check_count(), 0);

    // At 15 s, terminal is checked again and still Unavailable -> NO load, parks 30 s.
    let cp2 = rig.clock.wait_checkpoint();
    rig.clock.advance(Duration::from_secs(15)).unwrap();
    let _ = wait_for_active_wait_since(&rig.clock, cp2, start.after(Duration::from_secs(45))).await;
    assert_eq!(rig.wake.terminal_check_count(), 1);
    assert_eq!(rig.wake.load_count(), 0);

    // At 45 s, terminal confirms Absent -> load_session runs!
    rig.clock.advance(Duration::from_secs(30)).unwrap();
    rig.wake.wait_load_count(1).await;
    assert_eq!(rig.wake.terminal_check_count(), 2);

    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn host_shutdown_during_load_and_during_wait_drains_and_releases_provider_store() {
    // Subcase A: Host stops while a load is in flight (holding an upgraded Arc of the store).
    {
        let rig = setup_wake_rig().await;
        let (entered, _release) = rig.wake.hold_next_load();
        assert_eq!(
            rig.port
                .wake_if_managed(central_session(), req(1), WakeStartMode::LoadNow)
                .await,
            ApprovalNoticeDelivery::Kept
        );
        entered.notified().await;
        let WakeRig {
            store,
            supervisor,
            port,
            wake,
            ..
        } = rig;
        drop(port);
        drop(wake);
        supervisor.shutdown().await.unwrap();
        drop(supervisor);
        let owned = Arc::try_unwrap(store)
            .ok()
            .expect("provider_store must be uniquely owned after shutdown during load");
        owned.into_inner().close().await.unwrap();
    }

    // Subcase B: Host stops while a wake is parked on its 15 s retry wait.
    {
        let rig = setup_wake_rig().await;
        rig.wake.set_default_load(WakeSessionLoad::FailedForNow);
        let start = rig.clock.monotonic_now();
        let cp = rig.clock.wait_checkpoint();
        assert_eq!(
            rig.port
                .wake_if_managed(central_session(), req(2), WakeStartMode::LoadNow)
                .await,
            ApprovalNoticeDelivery::Kept
        );
        rig.wake.wait_load_count(1).await;
        let _ =
            wait_for_active_wait_since(&rig.clock, cp, start.after(Duration::from_secs(15))).await;
        let WakeRig {
            store,
            supervisor,
            port,
            wake,
            ..
        } = rig;
        drop(port);
        drop(wake);
        supervisor.shutdown().await.unwrap();
        drop(supervisor);
        let owned = Arc::try_unwrap(store)
            .ok()
            .expect("provider_store must be uniquely owned after shutdown during wait");
        owned.into_inner().close().await.unwrap();
    }
}
