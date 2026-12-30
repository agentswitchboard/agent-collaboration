#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
#[tokio::test]
async fn cache_warm_preserves_load_and_refuses_an_unavailable_pin_without_failover_or_hooks() {
    let ports = Ports::default();
    let (person, scope) = scope(1);
    let req = personal_pool(&person, &scope);
    let ctrl = controller(&ports, 0);
    let session = session(&scope, "warm");
    let a = add(&ports, &scope, 1).await;
    let (selected, _active) = ctrl
        .select_and_pin_new_session(&req, &session, None, true)
        .await
        .unwrap();
    assert_eq!(selected, a);
    let b = add(&ports, &scope, 2).await;
    let loads = || [a, b].map(|id| ctrl.load_snapshot_for(id).unwrap());
    let baseline = loads();
    assert_eq!(baseline[0].active_sessions, 1);
    assert_eq!(baseline[1], Default::default());
    let assert_neutral = || {
        assert_eq!(loads(), baseline);
        assert!(ports.0.events.lock().unwrap().is_empty());
    };

    let (pin, guard) = ctrl.acquire_cache_warm_pin(&req, &session).await.unwrap();
    assert_eq!(pin, a);
    assert_neutral();
    drop(guard);
    assert_neutral();

    let assert_refused = async |reason| {
        assert!(
            matches!(
                ctrl.acquire_cache_warm_pin(&req, &session).await,
                Err(ControllerError::Pinned(error)) if error.profile_id == a && error.reason == reason
            ),
            "expected the warm pin on A to be refused for {reason:?}"
        );
        assert_eq!(ports.pinned_profile(&session).await.unwrap(), Some(a));
        assert_neutral();
    };
    for (status, reason) in [
        (Admin::Draining, Reason::Draining),
        (Admin::Disabled, Reason::Disabled),
        (Admin::Retired, Reason::Retired),
    ] {
        ctrl.set_admin_status(a, status).await.unwrap();
        assert_refused(reason).await;
    }

    ctrl.set_admin_status(a, Admin::Enabled).await.unwrap();
    ctrl.observe_quota(&req, a, quota(100), Kind::AuthoritativeFull, false)
        .await
        .unwrap();
    assert_refused(Reason::RateLimitReached).await;
}

#[tokio::test]
async fn stored_warm_pin_checks_only_the_pinned_profile_for_each_auth_method() {
    for auth_method in [
        HarnessAuthMethod::OAuth,
        HarnessAuthMethod::SetupToken,
        HarnessAuthMethod::ApiKey,
    ] {
        let ports = Ports::default();
        let (owner, mut own) = scope(1);
        own.harness = Harness::Claude;
        let ctrl = controller(&ports, 0);
        let session = session(&own, "warm");
        ports
            .0
            .session_harnesses
            .lock()
            .unwrap()
            .insert(session.clone(), own.harness);
        let a = add_profile_with_auth(&ports, &own, 3, auth_method).await;
        let b = add(&ports, &own, 4).await;
        let warm = || ctrl.acquire_cache_warm_pin_for_pinned(&own.machine_id, &session);
        assert!(warm().await.unwrap().is_none());
        let wrong = String::from(Id::new_v7(1, [9; 10])).parse().unwrap();
        assert!(matches!(
            ctrl.acquire_cache_warm_pin_for_pinned(&wrong, &session)
                .await,
            Err(ControllerError::OutsideScope)
        ));
        ports.pin_if_absent(&session, a).await.unwrap();
        let assert_warm_effects = |expected: Option<Event>| {
            for id in [a, b] {
                assert_eq!(ctrl.load_snapshot_for(id).unwrap(), Default::default())
            }
            let events = std::mem::take(&mut *ports.0.events.lock().unwrap());
            assert_eq!(events, expected.as_slice());
            assert!(ports.0.samples.lock().unwrap().is_empty());
        };
        let assert_refused = async |reason, expected| {
            assert!(
                matches!(warm().await,Err(ControllerError::Pinned(err)) if err.profile_id==a && err.reason==reason),
                "{reason:?}"
            );
            assert_warm_effects(expected);
        };
        ports
            .0
            .probe_errors
            .lock()
            .unwrap()
            .insert(a, Error::Unavailable);
        let (chosen, guard) = warm().await.unwrap().unwrap();
        assert_eq!(chosen, a);
        drop(guard);
        assert_warm_effects(None);
        ports.0.probe_errors.lock().unwrap().clear();
        let (id, _guard) = warm().await.unwrap().unwrap();
        assert_eq!(id, a);
        assert_warm_effects(None);
        for (status, reason) in [
            (Admin::Draining, Reason::Draining),
            (Admin::Disabled, Reason::Disabled),
            (Admin::Retired, Reason::Retired),
        ] {
            ctrl.set_admin_status(a, status).await.unwrap();
            assert_refused(reason, None).await;
        }
        ctrl.set_admin_status(a, Admin::Enabled).await.unwrap();
        for (principal, alive, cooldown, reason, expected) in [
            (
                PrincipalHealth::SignedOut,
                true,
                None,
                Reason::SignedOut,
                None,
            ),
            (
                PrincipalHealth::ReauthRequired,
                true,
                None,
                Reason::ReauthRequired,
                Some(Event::AccountNeedsSignIn {
                    harness: Harness::Claude,
                    profile_id: a,
                    label: ProfileLabel::try_from("3".to_owned()).unwrap(),
                    reason: Reason::ReauthRequired,
                }),
            ),
            (
                PrincipalHealth::PrincipalMismatch,
                true,
                None,
                Reason::PrincipalMismatch,
                None,
            ),
            (
                PrincipalHealth::Unavailable,
                true,
                None,
                Reason::AuthUnavailable,
                None,
            ),
            (
                PrincipalHealth::Authenticated,
                false,
                None,
                Reason::RuntimeUnhealthy,
                Some(Event::AccountSignedIn {
                    harness: Harness::Claude,
                    profile_id: a,
                }),
            ),
            (
                PrincipalHealth::Authenticated,
                true,
                Some(101),
                Reason::CooldownActive,
                None,
            ),
        ] {
            ports
                .0
                .runtime_override
                .lock()
                .unwrap()
                .insert(a, (principal, alive, cooldown));
            assert_refused(reason, expected).await;
            assert_refused(reason, None).await;
        }
        ports.0.runtime_override.lock().unwrap().clear();
        let req = personal_pool(&owner, &own);
        for (health, reason) in [
            (quota(100), Reason::RateLimitReached),
            (
                ProfileQuotaHealth {
                    ordinary_usage_allowed: Some(false),
                    ..quota(1)
                },
                Reason::OrdinaryUsageDisallowed,
            ),
        ] {
            ctrl.observe_quota(&req, a, health, Kind::AuthoritativeFull, false)
                .await
                .unwrap();
            assert_refused(reason, None).await;
        }
        assert_eq!(ports.pinned_profile(&session).await.unwrap(), Some(a));
    }
}

#[tokio::test]
async fn entropy_failure_never_installs_a_pin_or_load() {
    let ports = Ports::default();
    let (owner, own) = scope(1);
    let ctrl = controller(&ports, 0);
    let a = add(&ports, &own, 3).await;
    let target = session(&own, "fresh");
    ports.0.entropy_failure.store(true, Ordering::SeqCst);
    assert!(matches!(
        ctrl.select_and_pin_new_session(&personal_pool(&owner, &own), &target, None, true)
            .await,
        Err(ControllerError::Port(Error::Unavailable))
    ));
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), None);
    assert_eq!(ctrl.load_snapshot_for(a).unwrap(), Default::default());
}
