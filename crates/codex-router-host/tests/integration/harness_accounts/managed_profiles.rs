//! Controller and adapter checks for deferred providers, independent of Host boot routing.
use super::*;
use AccountRouterHookEvent as Event;
use codex_router_host::MessageUnitExhaustionDelivery;
use delivery::{Observations, Routes};
pub(super) fn fixture_cli_paths(f: &Fixture) -> codex_router_host::HarnessCliPaths {
    let cli = f.root.canonicalize().unwrap().join("account-agent.ts");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/integration/harness_accounts/cursor-agent.ts");
    node_test_fixture::write_node_fixture(
        &cli,
        fixture.to_str().unwrap(),
        &serde_json::json!(f.root.join("unused")),
    )
    .unwrap();
    codex_router_host::HarnessCliPaths {
        claude: None,
        grok: Some(cli.clone()),
        cursor: Some(cli),
    }
}

async fn managed_runtime(
    f: &Fixture,
    observed: Arc<Observations>,
) -> HarnessAccountsRuntime<codex_router_host::HostAccountAdapterRegistry, ExhaustionDispatch<Routes>>
{
    let hooks = ExhaustionDispatch::new(
        f.scope.machine_id.clone(),
        Routes {
            pins: f.pins.clone(),
            observed: observed.clone(),
            remote: MessageUnitExhaustionDelivery::new(observed.clone(), observed),
        },
    );
    HarnessAccountsRuntime::compose_with_cli_paths(
        &f.root,
        &f.default_homes(),
        f.clock.clone(),
        f.pins.clone(),
        hooks,
        codex_router_host::HostAccountAdapterRegistry::new,
        fixture_cli_paths(f),
    )
    .await
    .unwrap()
}
pub(super) fn enrolled(f: &Fixture, n: u8) -> AccountProfile {
    let mut profile = f.profile(n);
    profile.principal_slot_id = Some(PrincipalSlotId::new_v7(1, [n; 10]));
    profile
}

#[tokio::test]
async fn the_controller_refuses_cross_provider_pins_on_write_and_restore() {
    for (target, pool) in [
        (AccountHarnessKind::Codex, AccountHarnessKind::Cursor),
        (AccountHarnessKind::Cursor, AccountHarnessKind::GrokBuild),
        (AccountHarnessKind::GrokBuild, AccountHarnessKind::Codex),
    ] {
        let mut f = Fixture::new().await;
        f.scope.harness = target;
        let session = f.record("wrong-endpoint", None).await;
        f.scope.harness = pool;
        let runtime = f.runtime(Events::default()).await;
        let controller = runtime.controller();
        let p = f.profile(3);
        controller.store().save_profile(&p).await.unwrap();
        // The pin store reports the harness its endpoint runs; the controller
        // owns the refusal.
        assert_eq!(f.pins.session_harness(&session).await, Ok(target));
        assert!(matches!(
            controller
                .select_and_pin_new_session(&f.request(&[]), &session, None, true)
                .await,
            Err(ControllerError::Port(AdapterPortError::NotSupported))
        ));
        assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), None);
        {
            let mut store = f.store.lock().await;
            let target = store
                .session_target(&session.session_id)
                .await
                .unwrap()
                .unwrap();
            store
                .pin_account_profile_if_absent(&target, p.profile_id.as_uuid())
                .await
                .unwrap();
        }
        assert!(matches!(
            controller
                .acquire_pinned_session(&f.request(&[]), &session, true)
                .await,
            Err(ControllerError::Port(AdapterPortError::NotSupported))
        ));
    }
}

#[tokio::test]
async fn cursor_pins_restore_and_parser_driven_exhaustion_reaches_the_delegate_parent() {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Cursor;
    let observed = Arc::new(Observations::default());
    let runtime = managed_runtime(&f, observed.clone()).await;
    let store = runtime.controller().store();
    store.save_profile(&enrolled(&f, 3)).await.unwrap();
    let session = f.record("first", Some("parent")).await;
    let other = f.record("second", Some("parent")).await;
    let active = [session.clone(), other.clone()];
    let request = f.request(&active);
    let (a, spec, guard) = runtime
        .select_and_pin_cursor_session(&request, &session, None)
        .await
        .unwrap();
    let old = spec.door_epoch;
    assert_eq!(runtime.cursor_runtime_status(a).unwrap(), (false, None));
    assert!(
        runtime
            .validate_cursor_prompt_dispatch(&session, a, old)
            .is_err()
    );
    assert!(
        runtime
            .acquire_cache_warm_pin(&request, &session)
            .await
            .is_err()
    );
    runtime.confirm_cursor_door_ready(&session, &spec).unwrap();
    runtime
        .validate_cursor_prompt_dispatch(&session, a, old)
        .unwrap();
    let _warm = runtime
        .acquire_cache_warm_pin(&request, &session)
        .await
        .unwrap();
    runtime.on_cursor_door_crashed(a, old).unwrap();
    assert_eq!(
        runtime.cursor_runtime_status(a).unwrap(),
        (false, Some(1100))
    );
    assert!(
        runtime
            .validate_cursor_prompt_dispatch(&session, a, old)
            .is_err()
    );
    drop(guard);
    assert!(
        runtime
            .controller()
            .acquire_pinned_session(&request, &session, true)
            .await
            .is_err()
    );
    f.clock.advance(Duration::from_millis(1000)).unwrap();
    assert_eq!(runtime.cursor_runtime_status(a).unwrap(), (true, None));
    let (pinned, restart, _active) = runtime
        .restore_pinned_cursor_session(&request, &session)
        .await
        .unwrap();
    assert_eq!(pinned, a);
    assert_eq!(
        restart.mode,
        LaunchMode::RestorePinned {
            session: session.clone()
        }
    );
    assert!(restart.door_epoch > old);
    runtime
        .confirm_cursor_door_ready(&session, &restart)
        .unwrap();
    assert!(
        runtime
            .validate_cursor_prompt_dispatch(&session, a, old)
            .is_err()
    );
    runtime
        .validate_cursor_prompt_dispatch(&session, a, restart.door_epoch)
        .unwrap();
    store.save_profile(&enrolled(&f, 4)).await.unwrap();
    let mut outsider = enrolled(&f, 5);
    outsider.owner_person_id = String::from(key(9)).parse().unwrap();
    store.save_profile(&outsider).await.unwrap();
    let mut foreign = f.profile(6);
    foreign.harness = AccountHarnessKind::Codex;
    store.save_profile(&foreign).await.unwrap();
    runtime
        .record_cursor_rate_limit_response(&request, a, br#"{"status":429,"retry_after_secs":60}"#)
        .await
        .unwrap();
    let (b, next, _guard) = runtime
        .select_and_pin_cursor_session(&request, &other, Some(a))
        .await
        .unwrap();
    assert_eq!(b, key(4));
    runtime.confirm_cursor_door_ready(&other, &next).unwrap();
    assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(a));
    for _ in 0..2 {
        runtime
            .record_cursor_rate_limit_response(
                &request,
                b,
                br#"{"error":{"code":"spend_limit_reached","reset_at":"1970-01-01T00:02:00Z"}}"#,
            )
            .await
            .unwrap();
    }
    assert!(
        runtime
            .select_and_pin_cursor_session(&request, &f.record("third", None).await, None)
            .await
            .is_err()
    );
    {
        let events = observed.events.lock().unwrap();
        assert!(
            matches!(events.as_slice(),[Event::AccountFailoverTriggered{from_profile_id,to_profile_id,..},Event::AllAccountsExhausted{earliest_reset_at_ms:Some(61100),time_until_earliest_reset_ms:Some(60000),..}] if *from_profile_id==a && *to_profile_id==b),
            "{events:?}"
        );
        let notices = observed.local.lock().unwrap();
        assert_eq!(notices.len(), 3);
        for session in &active {
            assert_eq!(
                notices
                    .iter()
                    .filter(|(target, _)| target == session)
                    .count(),
                1
            );
        }
        let (recipient, body) = notices
            .iter()
            .find(|(target, _)| target.session_id.as_str() == "parent")
            .unwrap();
        assert!(notices.iter().all(|(_, text)| text == body));
        assert_eq!(recipient.session_id.as_str(), "parent");
        assert!(
            body.contains("earliest_reset_at_ms=61100")
                && body.contains("time_until_earliest_reset_ms=60000")
        );
    }
    let retry = f.record("retry", None).await;
    f.clock.advance(Duration::from_millis(59_999)).unwrap();
    assert!(matches!(
        runtime
            .select_and_pin_cursor_session(&request, &retry, None)
            .await,
        Err(codex_router_host::HarnessAccountsError::Controller(
            ControllerError::Selection(SelectionError::Exhausted(pool)))) if pool.details().earliest_reset_at_ms == Some(61_100) && pool.details().time_until_earliest_reset_ms == Some(1)
    ));
    assert_eq!(f.pins.pinned_profile(&retry).await.unwrap(), None);
    assert_eq!(observed.events.lock().unwrap().len(), 2);
    f.clock.advance(Duration::from_millis(1)).unwrap();
    let (winner, launch, _reservation) = runtime
        .select_and_pin_cursor_session(&request, &retry, None)
        .await
        .unwrap();
    assert_eq!(winner, a);
    runtime.confirm_cursor_door_ready(&retry, &launch).unwrap();
    assert_eq!(f.pins.pinned_profile(&retry).await.unwrap(), Some(a));
    let events = observed.events.lock().unwrap();
    assert!(
        matches!(events.as_slice(), [Event::AccountFailoverTriggered{..},
        Event::AllAccountsExhausted{episode_id: exhausted,..},Event::PoolRecovered{episode_id: recovered,healthy_count:1,observed_at_ms:61_100,..}] if exhausted==recovered)
    );
}

#[tokio::test]
async fn verified_cursor_turn_recovers_before_the_deadline() {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Cursor;
    let observed = Arc::new(Observations::default());
    let runtime = managed_runtime(&f, observed.clone()).await;
    let p = enrolled(&f, 4);
    runtime.controller().store().save_profile(&p).await.unwrap();
    let request = f.request(&[]);
    runtime
        .record_cursor_rate_limit_response(
            &request,
            p.profile_id,
            br#"{"status":429,"retry_after_secs":60}"#,
        )
        .await
        .unwrap();
    assert!(matches!(
        observed.events.lock().unwrap().as_slice(),
        [Event::AllAccountsExhausted {
            earliest_reset_at_ms: Some(60_100),
            ..
        }]
    ));
    runtime
        .record_cursor_turn_ok(&request, p.profile_id)
        .await
        .unwrap();
    assert!(matches!(
        observed.events.lock().unwrap().last(),
        Some(Event::PoolRecovered {
            healthy_count: 1,
            ..
        })
    ));
}
#[tokio::test]
async fn grok_pins_restore_and_parser_driven_exhaustion_reaches_the_delegate_parent() {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::GrokBuild;
    let observed = Arc::new(Observations::default());
    let runtime = managed_runtime(&f, observed.clone()).await;
    let store = runtime.controller().store();
    store.save_profile(&enrolled(&f, 3)).await.unwrap();
    let session = f.record("first", Some("parent")).await;
    let other = f.record("second", Some("parent")).await;
    let active = [session.clone(), other.clone()];
    let request = f.request(&active);
    let (a, spec, guard) = runtime
        .select_and_pin_grok_session(&request, &session, None)
        .await
        .unwrap();
    let old = spec.door_epoch;
    assert_eq!(runtime.grok_runtime_status(a).unwrap(), (false, None));
    assert!(
        runtime
            .validate_grok_prompt_dispatch(&session, a, old)
            .is_err()
    );
    assert!(
        runtime
            .acquire_cache_warm_pin(&request, &session)
            .await
            .is_err()
    );
    runtime.confirm_grok_door_ready(&session, &spec).unwrap();
    runtime
        .validate_grok_prompt_dispatch(&session, a, old)
        .unwrap();
    let _warm = runtime
        .acquire_cache_warm_pin(&request, &session)
        .await
        .unwrap();
    runtime.on_grok_door_crashed(a, old).unwrap();
    assert_eq!(runtime.grok_runtime_status(a).unwrap(), (false, Some(1100)));
    assert!(
        runtime
            .validate_grok_prompt_dispatch(&session, a, old)
            .is_err()
    );
    drop(guard);
    assert!(
        runtime
            .controller()
            .acquire_pinned_session(&request, &session, true)
            .await
            .is_err()
    );
    f.clock.advance(Duration::from_millis(1000)).unwrap();
    assert_eq!(runtime.grok_runtime_status(a).unwrap(), (true, None));
    let (pinned, restart, _active) = runtime
        .restore_pinned_grok_session(&request, &session)
        .await
        .unwrap();
    assert_eq!(pinned, a);
    assert_eq!(
        restart.mode,
        LaunchMode::RestorePinned {
            session: session.clone()
        }
    );
    assert!(restart.door_epoch > old);
    runtime.confirm_grok_door_ready(&session, &restart).unwrap();
    assert!(
        runtime
            .validate_grok_prompt_dispatch(&session, a, old)
            .is_err()
    );
    runtime
        .validate_grok_prompt_dispatch(&session, a, restart.door_epoch)
        .unwrap();
    store.save_profile(&enrolled(&f, 4)).await.unwrap();
    let mut outsider = enrolled(&f, 5);
    outsider.owner_person_id = String::from(key(9)).parse().unwrap();
    store.save_profile(&outsider).await.unwrap();
    let mut foreign = f.profile(6);
    foreign.harness = AccountHarnessKind::Codex;
    store.save_profile(&foreign).await.unwrap();
    runtime
        .record_grok_usage_probe(
            &request,
            a,
            br#"{"weekly":{"limit":50,"used":50,"reset":61100}}"#,
        )
        .await
        .unwrap();
    let (b, next, _guard) = runtime
        .select_and_pin_grok_session(&request, &other, Some(a))
        .await
        .unwrap();
    assert_eq!(b, key(4));
    runtime.confirm_grok_door_ready(&other, &next).unwrap();
    assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(a));
    for _ in 0..2 {
        runtime
            .record_grok_rate_limit_response(
                &request,
                b,
                br#"{"error":{"code":"spend_limit_reached","reset_at":"1970-01-01T00:02:00Z"}}"#,
            )
            .await
            .unwrap();
    }
    assert!(
        runtime
            .select_and_pin_grok_session(&request, &f.record("third", None).await, None)
            .await
            .is_err()
    );
    {
        let events = observed.events.lock().unwrap();
        assert!(
            matches!(events.as_slice(),[Event::AccountFailoverTriggered{from_profile_id,to_profile_id,..},Event::AllAccountsExhausted{earliest_reset_at_ms:Some(61100),time_until_earliest_reset_ms:Some(60000),..}] if *from_profile_id==a && *to_profile_id==b),
            "{events:?}"
        );
        let notices = observed.local.lock().unwrap();
        assert_eq!(notices.len(), 3);
        for session in &active {
            assert_eq!(
                notices
                    .iter()
                    .filter(|(target, _)| target == session)
                    .count(),
                1
            );
        }
        let (recipient, body) = notices
            .iter()
            .find(|(target, _)| target.session_id.as_str() == "parent")
            .unwrap();
        assert!(notices.iter().all(|(_, text)| text == body));
        assert_eq!(recipient.session_id.as_str(), "parent");
        assert!(
            body.contains("earliest_reset_at_ms=61100")
                && body.contains("time_until_earliest_reset_ms=60000")
        );
    }
    runtime
        .record_grok_usage_probe(
            &request,
            b,
            br#"{"weekly":{"used_percent":20,"reset":120000}}"#,
        )
        .await
        .unwrap();
    assert!(matches!(
        observed.events.lock().unwrap().last(),
        Some(Event::PoolRecovered {
            healthy_count: 1,
            ..
        })
    ));
}
