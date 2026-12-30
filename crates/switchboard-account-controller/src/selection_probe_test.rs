use super::*;

#[tokio::test]
async fn failed_probe_is_local_to_one_profile_during_selection_and_observation() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let unavailable = add(&ports, &own, 1).await;
    let healthy = add(&ports, &own, 2).await;
    ports
        .0
        .probe_errors
        .lock()
        .unwrap()
        .insert(unavailable, Error::Unavailable);
    let ctrl = controller(&ports, 0);
    let target = session(&own, "healthy-sibling");
    let (winner, _guard) = ctrl
        .select_and_pin_new_session(&req, &target, None, true)
        .await
        .unwrap();
    assert_eq!(winner, healthy);
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), Some(healthy));
    ctrl.observe_quota(&req, healthy, quota(25), Kind::AuthoritativeFull, true)
        .await
        .unwrap();
    assert_eq!(ports.0.samples.lock().unwrap().len(), 1);
    assert!(ports.0.events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_probes_report_each_profile_and_allow_a_later_retry() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let ids = [add(&ports, &own, 1).await, add(&ports, &own, 2).await];
    ports
        .0
        .probe_errors
        .lock()
        .unwrap()
        .extend(ids.map(|id| (id, Error::Unavailable)));
    let ctrl = controller(&ports, 0);
    for id in ids {
        ctrl.set_weekly_floor(id, Some(1000)).await.unwrap();
    }
    let target = session(&own, "retry");
    let Err(ControllerError::Selection(SelectionError::NoneAvailable(details))) = ctrl
        .select_and_pin_new_session(&req, &target, None, true)
        .await
    else {
        panic!("expected scoped selection refusal");
    };
    assert_eq!(
        details.per_profile_reasons,
        BTreeMap::from(ids.map(|id| (id, Reason::QuotaUnavailable)))
    );
    assert_eq!(details.earliest_reset_at_ms, None);
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), None);
    assert!(ports.0.events.lock().unwrap().is_empty());
    assert_eq!(details.per_profile_breakdowns.len(), 2);
    assert!(
        details
            .per_profile_breakdowns
            .iter()
            .all(|b| b.reason == Reason::QuotaUnavailable && b.windows.is_empty())
    );
    for id in ids {
        assert_eq!(
            details.weekly_usage_failures.get(&id),
            Some(&switchboard_account_machines::WeeklyUsageFailure::ProbeUnavailable)
        );
    }
    let message =
        crate::format_selection_refusal(&own, &SelectionError::NoneAvailable(details), None);
    for name in ["1", "2"] {
        assert!(
            message.contains(&format!("weekly usage check for account \"{name}\"")),
            "{message}"
        );
    }
    assert!(message.contains("no fresh weekly quota"));
    let before = ports.0.quota_probes.load(Ordering::Relaxed);
    let reads = ctrl.run_usage_reads(&own.machine_id, |_| vec![]);
    tokio::pin!(reads);
    tokio::select! { biased; () = &mut reads => panic!("read loop stopped"), () = std::future::ready(()) => {} }
    assert_eq!(
        ports.0.quota_probes.load(Ordering::Relaxed),
        before + 2,
        "immediate retries without advancing the clock"
    );
    ports.0.probe_errors.lock().unwrap().remove(&ids[1]);
    assert_eq!(
        ctrl.select_and_pin_new_session(&req, &target, None, true)
            .await
            .unwrap()
            .0,
        ids[1]
    );
}

#[tokio::test]
async fn unsupported_probe_allows_a_session_until_an_explicit_429() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    ports
        .0
        .probe_errors
        .lock()
        .unwrap()
        .insert(id, Error::NotSupported);
    let ctrl = controller(&ports, 0);
    let target = session(&own, "unmetered");
    assert_eq!(
        ctrl.select_and_pin_new_session(&req, &target, None, true)
            .await
            .unwrap()
            .0,
        id
    );
    let blocked = ProfileQuotaHealth {
        observed_at_ms: 100,
        rate_limit_reached_type: Some(
            switchboard_account_contracts::RateLimitReachedType::AccountQuota,
        ),
        ..Default::default()
    };
    ctrl.observe_quota(&req, id, blocked, Kind::SparseIncremental, true)
        .await
        .unwrap();
    assert!(matches!(
        ctrl.select_and_pin_new_session(&req, &session(&own, "after-429"), None, true)
            .await,
        Err(ControllerError::Selection(_))
    ));
}

#[tokio::test]
async fn a_free_sibling_serves_and_a_sole_locked_account_waits_without_exhaustion() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    let release = Arc::new(tokio::sync::Notify::new());
    ports.0.held.lock().unwrap().insert(id, release.clone());
    let clock = clock();
    let ctrl = controller_at(&ports, 0, clock.clone());
    let target = session(&own, "waiting");
    let mut create = std::pin::pin!(ctrl.select_and_pin_new_session(&req, &target, None, true));
    tokio::select! { biased; _ = &mut create => panic!("locked create settled"), () = std::future::ready(()) => {} }
    clock.advance(std::time::Duration::from_secs(59)).unwrap();
    tokio::select! { biased; _ = &mut create => panic!("locked create timed out"), () = std::future::ready(()) => {} }
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), None);
    let sibling = add(&ports, &own, 2).await;
    let other = session(&own, "sibling");
    let (selected, _guard) = ctrl
        .select_and_pin_new_session(&req, &other, None, true)
        .await
        .unwrap();
    assert_eq!(selected, sibling);
    let (_, _load) = ctrl
        .acquire_pinned_session(&req, &other, true)
        .await
        .unwrap();
    ctrl.set_admin_status(sibling, Admin::Disabled)
        .await
        .unwrap();
    ports.0.held.lock().unwrap().remove(&id);
    release.notify_one();
    let (selected, _guard) = create.await.unwrap();
    assert_eq!(selected, id);
    assert!(ports.0.events.lock().unwrap().is_empty());
}

/// Such as two accounts whose programs do not start. Each is waited for once.
#[tokio::test]
async fn accounts_that_cannot_serve_after_a_wait_are_not_waited_for_again() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let release = Arc::new(tokio::sync::Notify::new());
    for seed in [1, 2] {
        let id = add(&ports, &own, seed).await;
        ports.0.held.lock().unwrap().insert(id, release.clone());
        ports
            .0
            .runtime_override
            .lock()
            .unwrap()
            .insert(id, (PrincipalHealth::Unavailable, false, None));
    }
    let ctrl = controller(&ports, 0);
    let target = session(&own, "refused");
    let mut create = std::pin::pin!(ctrl.select_and_pin_new_session(&req, &target, None, true));
    for _ in [1, 2] {
        tokio::select! { biased; _ = &mut create => panic!("it did not wait"), () = std::future::ready(()) => {} }
        // One of them ends its wait, and only one.
        release.notify_one();
    }
    assert!(matches!(create.await, Err(ControllerError::Selection(_))));
}

#[tokio::test]
async fn a_refresh_checks_free_profiles_before_a_waiting_sibling_returns() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let held = add(&ports, &own, 1).await;
    let free = add(&ports, &own, 2).await;
    let release = Arc::new(tokio::sync::Notify::new());
    ports.0.held.lock().unwrap().insert(held, release.clone());
    let ctrl = controller(&ports, 0);
    let mut refresh = std::pin::pin!(ctrl.refresh_pool(&req));
    tokio::select! {
        biased;
        _ = &mut refresh => panic!("check finished with a profile locked"),
        () = std::future::ready(()) => {}
    }
    assert!(ctrl.quota_health(free).unwrap().is_some());
    assert!(ctrl.quota_health(held).unwrap().is_none());
    ports.0.held.lock().unwrap().remove(&held);
    release.notify_one();
    refresh.await.unwrap();
    assert!(ctrl.quota_health(held).unwrap().is_some());
}

#[tokio::test]
async fn a_stuck_update_returns_the_label_without_a_pin_or_an_episode_and_can_retry() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    let label = ports.load_profile(id).await.unwrap().unwrap().label;
    let busy = switchboard_account_contracts::BusyAccounts::one(label.clone());
    ports
        .0
        .probe_errors
        .lock()
        .unwrap()
        .insert(id, Error::Busy(busy));
    let ctrl = controller(&ports, 0);
    let target = session(&own, "stuck");
    let Err(ControllerError::Selection(reason @ SelectionError::Busy(_))) = ctrl
        .select_and_pin_new_session(&req, &target, None, true)
        .await
    else {
        panic!("expected busy")
    };
    assert_eq!(
        crate::format_human_exhaustion_refusal(&own, &reason),
        format!(
            "Account {:?} has been in use by another update on this Mac for over a minute. Nothing was started or sent. Try again, choose another account, or close the program that is updating it.",
            label.as_str()
        )
    );
    assert!(ports.pinned_profile(&target).await.unwrap().is_none());
    assert!(ports.0.events.lock().unwrap().is_empty());
    ports.0.probe_errors.lock().unwrap().clear();
    assert_eq!(
        ctrl.select_and_pin_new_session(&req, &target, None, true)
            .await
            .unwrap()
            .0,
        id
    );
}

#[tokio::test]
async fn claude_skips_inapplicable_reads_until_the_next_sign_in() {
    for auth in [HarnessAuthMethod::SetupToken, HarnessAuthMethod::ApiKey] {
        let ports = Ports::default();
        let (person, mut scope) = scope(1);
        scope.harness = Harness::Claude;
        let id = add_profile_with_auth(&ports, &scope, 1, auth).await;
        let profile = ports.load_profile(id).await.unwrap().unwrap();
        ports
            .0
            .probe_errors
            .lock()
            .unwrap()
            .insert(id, Error::NotSupported);
        let ctrl = controller(&ports, 0);
        let request = personal_pool(&person, &scope);
        for _ in 0..2 {
            assert!(ctrl.select_for_new_session(&request).await.is_ok());
        }
        assert_eq!(ports.0.quota_probes.load(Ordering::Relaxed), 1);
        ctrl.sign_in_saved(&profile).await;
        ports.0.probe_errors.lock().unwrap().clear();
        assert!(ctrl.select_for_new_session(&request).await.is_ok());
        assert_eq!(ports.0.quota_probes.load(Ordering::Relaxed), 2);
    }
}

#[tokio::test]
async fn a_claude_report_survives_contention_with_the_immediate_usage_read() {
    let ports = Ports::default();
    let (person, mut own) = scope(1);
    own.harness = Harness::Claude;
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    let ctrl = controller(&ports, 0);
    let release = Arc::new(tokio::sync::Notify::new());
    ports.0.held.lock().unwrap().insert(id, release.clone());

    let blocked = ProfileQuotaHealth {
        ordinary_usage_allowed: Some(false),
        ..quota(100)
    };
    let report = ctrl.observe_quota(&req, id, blocked, Kind::SparseIncremental, true);
    tokio::pin!(report);
    tokio::select! {
        biased;
        result = &mut report => panic!("dropped the contended report: {result:?}"),
        () = std::future::ready(()) => {}
    }
    assert!(ctrl.quota_health(id).unwrap().is_some());
    ports
        .0
        .probe_errors
        .lock()
        .unwrap()
        .insert(id, Error::Unavailable);
    let reads = ctrl.run_usage_reads(&own.machine_id, |_| vec![]);
    tokio::pin!(reads);
    tokio::select! {
        biased;
        () = &mut reads => panic!("read loop stopped"),
        () = std::future::ready(()) => {}
    }
    assert_eq!(ports.0.quota_probes.load(Ordering::Relaxed), 1);
    assert!(ports.0.events.lock().unwrap().is_empty());
    ports.0.held.lock().unwrap().remove(&id);
    release.notify_one();
    report.await.unwrap();
    assert!(matches!(
        ports.0.events.lock().unwrap().as_slice(),
        [Event::AllAccountsExhausted { .. }]
    ));
}
