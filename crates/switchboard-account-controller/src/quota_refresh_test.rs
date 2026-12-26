use super::*;
use router_clock::RuntimeClock;
use std::time::Duration;
use switchboard_account_contracts::RateLimitReachedType as Limit;

struct RefreshProbe {
    clock: Arc<ManualClock>,
    calls: Arc<AtomicU64>,
    response: Result<ProfileQuotaHealth, Error>,
    advance_ms: u64,
}

impl AccountAdapterRegistry for RefreshProbe {
    async fn runtime_status(&self, _: &AccountProfile) -> Result<RuntimeStatus, Error> {
        Ok(RuntimeStatus {
            principal: PrincipalHealth::Authenticated,
            runtime_alive: true,
            cooldown_until_ms: None,
        })
    }

    async fn initial_quota(&self, _: &AccountProfile) -> Result<ProfileQuotaHealth, Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        tokio::task::yield_now().await;
        self.clock
            .advance(Duration::from_millis(self.advance_ms))
            .unwrap();
        let mut reading = self.response.clone()?;
        reading.observed_at_ms += self.clock.utc_now().timestamp_millis() - 100;
        Ok(reading)
    }
}

fn refusal() -> ProfileQuotaHealth {
    ProfileQuotaHealth {
        observed_at_ms: 100,
        ordinary_usage_allowed: Some(false),
        rate_limit_reached_type: Some(Limit::UntimedOrdinaryQuota),
        ..Default::default()
    }
}

fn probing_controller(
    ports: &Ports,
    calls: Arc<AtomicU64>,
    response: Result<ProfileQuotaHealth, Error>,
    advance_ms: u64,
) -> AccountController<Ports, Ports, Ports, RefreshProbe> {
    let clock = clock();
    let state = ports.0.clone();
    AccountController::new(
        clock.clone(),
        move || {
            let mut bytes = [0; 10];
            bytes[2..]
                .copy_from_slice(&state.sequence.fetch_add(1, Ordering::Relaxed).to_be_bytes());
            Ok(bytes)
        },
        ports.clone(),
        ports.clone(),
        ports.clone(),
        RefreshProbe {
            clock,
            calls,
            response,
            advance_ms,
        },
        10000,
    )
}

#[tokio::test]
async fn refresh_observed_after_io_closes_the_episode_once() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    let calls = Arc::new(AtomicU64::new(0));
    let ctrl = probing_controller(&ports, calls.clone(), Ok(quota(10)), 7);
    ctrl.observe_quota(&req, id, refusal(), Kind::AuthoritativeFull, false)
        .await
        .unwrap();

    let effects = ctrl
        .observe_quota(&req, id, quota(20), Kind::SparseIncremental, true)
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(effects.is_empty());
    assert_eq!(
        ctrl.quota_health(id).unwrap(),
        Some(ProfileQuotaHealth {
            observed_at_ms: 107,
            ..quota(10)
        })
    );
    assert_eq!(
        ports
            .0
            .samples
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .1
            .observed_at_ms,
        107
    );
    let events = ports.0.events.lock().unwrap();
    let [
        Event::AllAccountsExhausted {
            episode_id: opened, ..
        },
        Event::PoolRecovered {
            episode_id: closed,
            observed_at_ms: 107,
            healthy_count: 1,
            ..
        },
    ] = events.as_slice()
    else {
        panic!("expected one exhaustion and one recovery: {events:?}")
    };
    assert_eq!(opened, closed);
}

#[tokio::test]
async fn unavailable_unsupported_empty_and_out_of_order_reads_keep_the_refusal() {
    for response in [
        Err(Error::Unavailable),
        Err(Error::NotSupported),
        Ok(ProfileQuotaHealth {
            observed_at_ms: 100,
            ..Default::default()
        }),
        Ok(ProfileQuotaHealth {
            observed_at_ms: 99,
            ..quota(0)
        }),
        Ok(ProfileQuotaHealth {
            observed_at_ms: 101,
            ..quota(0)
        }),
    ] {
        let ports = Ports::default();
        let (person, own) = scope(1);
        let req = personal_pool(&person, &own);
        let id = add(&ports, &own, 1).await;
        let calls = Arc::new(AtomicU64::new(0));
        let ctrl = probing_controller(&ports, calls.clone(), response, 0);
        let mut blocked = refusal();
        blocked.credits_unlimited = Some(false);
        ctrl.observe_quota(&req, id, blocked, Kind::AuthoritativeFull, false)
            .await
            .unwrap();
        let effects = ctrl
            .observe_quota(&req, id, quota(20), Kind::SparseIncremental, false)
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(effects, [AccountHealthEffect::RefreshRateLimits]);
        let current = ctrl.quota_health(id).unwrap().unwrap();
        assert_eq!(current.credits_unlimited, Some(false));
        assert_eq!(current.windows, quota(20).windows);
        assert_eq!(
            current.rate_limit_reached_type,
            Some(Limit::UntimedOrdinaryQuota)
        );
        assert!(ctrl.select_for_new_session(&req).await.is_err());
        assert!(matches!(
            &ports.0.events.lock().unwrap()[..],
            [Event::AllAccountsExhausted { .. }]
        ));
    }
}

#[tokio::test]
async fn eight_overlapping_hints_share_one_read() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    let calls = Arc::new(AtomicU64::new(0));
    let ctrl = probing_controller(&ports, calls.clone(), Ok(quota(0)), 0);
    ctrl.observe_quota(&req, id, refusal(), Kind::AuthoritativeFull, false)
        .await
        .unwrap();
    let hint = || ctrl.observe_quota(&req, id, quota(20), Kind::SparseIncremental, false);

    let (a, b, c, d, e, f, g, h) = tokio::join!(
        hint(),
        hint(),
        hint(),
        hint(),
        hint(),
        hint(),
        hint(),
        hint()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    for result in [a, b, c, d, e, f, g, h] {
        assert_eq!(result.unwrap(), [AccountHealthEffect::RefreshRateLimits]);
    }
    // Every hint after the first advanced the generation during the read.
    assert_eq!(
        ctrl.quota_health(id)
            .unwrap()
            .unwrap()
            .ordinary_usage_allowed,
        Some(false)
    );
}

#[tokio::test]
async fn same_tick_refusal_wins_over_an_in_flight_healthy_read() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    let calls = Arc::new(AtomicU64::new(0));
    let ctrl = probing_controller(&ports, calls.clone(), Ok(quota(0)), 0);
    let observe = |q| ctrl.observe_quota(&req, id, q, Kind::SparseIncremental, false);
    observe(quota(10)).await.unwrap();
    observe(refusal()).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let mut first = Box::pin(observe(quota(20)));
    assert!(
        first
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
            .is_pending()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let later = ProfileQuotaHealth {
        rate_limit_reached_type: Some(Limit::SpendLimit),
        spend_control_reached: Some(true),
        ..refusal()
    };
    observe(later).await.unwrap();
    let before = ctrl.quota_health(id).unwrap().unwrap();
    assert_eq!(before.rate_limit_reached_type, Some(Limit::SpendLimit));
    assert_eq!(
        first.await.unwrap(),
        [AccountHealthEffect::RefreshRateLimits]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(ctrl.quota_health(id).unwrap(), Some(before));
    assert!(matches!(
        &ports.0.events.lock().unwrap()[..],
        [Event::AllAccountsExhausted { .. }]
    ));
}

#[tokio::test]
async fn cancelling_a_refresh_releases_its_profile() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    let calls = Arc::new(AtomicU64::new(0));
    let ctrl = probing_controller(&ports, calls.clone(), Ok(quota(0)), 0);
    ctrl.observe_quota(&req, id, refusal(), Kind::AuthoritativeFull, false)
        .await
        .unwrap();
    let refresh = || ctrl.observe_quota(&req, id, quota(10), Kind::SparseIncremental, false);
    let mut first = Box::pin(refresh());
    assert!(
        first
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
            .is_pending()
    );
    drop(first);
    assert!(refresh().await.unwrap().is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn refreshing_without_telemetry_preserves_the_previous_refusal() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    let calls = Arc::new(AtomicU64::new(0));
    let ctrl = probing_controller(
        &ports,
        calls.clone(),
        Ok(ProfileQuotaHealth {
            observed_at_ms: 100,
            ..Default::default()
        }),
        0,
    );
    ctrl.observe_quota(&req, id, refusal(), Kind::AuthoritativeFull, false)
        .await
        .unwrap();
    let before = ctrl.quota_health(id).unwrap();
    let reads = calls.load(Ordering::SeqCst);
    ctrl.refresh_pool(&req).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), reads + 1);
    assert_eq!(ctrl.quota_health(id).unwrap(), before);
}
