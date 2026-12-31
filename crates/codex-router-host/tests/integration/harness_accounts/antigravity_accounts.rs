//! Antigravity sessions through the shared controller: sticky pins, strict same-provider
//! failover, exhaustion with time left, crash fencing, cold restore, cross-person
//! refusal and five-harness dispatch.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use antigravity_account_adapter::{AntigravityAdapterError, parse_agy_usage_json};
use codex_router_host::{HarnessAccountsError, HostAccountAdapterRegistry};
use std::os::unix::fs::MetadataExt;

async fn antigravity_fixture() -> Fixture {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Antigravity;
    f
}

/// A real `agy usage --json` envelope whose weekly Gemini window is empty and resets at
/// 200 100 ms, observed at the fixture clock's 100 ms.
fn agy_exhausted() -> ProfileQuotaHealth {
    let report = br#"{"conversation_id":"","status":"SUCCESS","response":"...","command":{
        "name":"usage","data":{"groups":[
          {"name":"Gemini Models","buckets":[
            {"id":"gemini-weekly","window":"weekly","remaining_fraction":0,
             "reset_time":"1970-01-01T00:03:20.100Z"},
            {"id":"gemini-5h","window":"5h","remaining_fraction":0.5,
             "reset_time":"1970-01-01T05:00:00Z"}]},
          {"name":"Claude and GPT models","buckets":[
            {"id":"3p-weekly","window":"weekly","remaining_fraction":1}]}]}}}"#;
    let health = parse_agy_usage_json(report, 100).unwrap();
    assert_eq!(health.ordinary_usage_allowed, Some(false));
    health
}

#[tokio::test]
async fn antigravity_failover_is_sticky_per_session_and_stays_on_the_provider() {
    let f = antigravity_fixture().await;
    let hooks = Arc::new(Events::default());
    let runtime = f.runtime(hooks.clone()).await;
    let ctrl = runtime.controller();
    let store = ctrl.store();
    store.save_profile(&f.profile(3)).await.unwrap();
    store.save_profile(&f.profile(4)).await.unwrap();
    for (seed, harness) in [
        (5, AccountHarnessKind::Claude),
        (6, AccountHarnessKind::Codex),
    ] {
        let mut other = f.profile(seed);
        other.harness = harness;
        store.save_profile(&other).await.unwrap();
    }
    let sessions = [
        f.record("one", None).await,
        f.record("two", None).await,
        f.record("three", None).await,
    ];
    let [one, two, three] = &sessions;
    let req = f.request(&sessions);
    let (a, spec, first) = runtime
        .select_and_pin_antigravity_session(&req, one, None)
        .await
        .unwrap();
    runtime.confirm_antigravity_launch(one, &spec).unwrap();
    assert!(a == key(3) || a == key(4));
    let b = if a == key(3) { key(4) } else { key(3) };
    assert_eq!(spec.mode, LaunchMode::Create);
    let expected = f
        .root
        .join("accounts/antigravity")
        .join(String::from(a))
        .join("home");
    assert_eq!(spec.profile_home, expected);
    for dir in [&expected, &expected.join(".gemini/antigravity-cli")] {
        assert_eq!(
            std::fs::symlink_metadata(dir).unwrap().mode() & 0o7777,
            0o700
        );
    }
    assert_eq!(spec.override_value("HOME"), expected.to_str());
    assert_eq!(
        spec.override_value("AGY_CLI_FORCE_FILE_TOKEN_STORAGE"),
        Some("1")
    );
    assert_eq!(
        spec.arguments[..4],
        [
            "acp",
            "--process-per-session",
            "--gemini-dir",
            f.root.join(".gemini").to_str().unwrap()
        ]
    );
    assert!(
        spec.env_overrides
            .iter()
            .all(|(n, _)| n != "GEMINI_API_KEY")
    );
    assert!(
        !f.root.join(".gemini").exists(),
        "the default Gemini directory is untouched"
    );
    ctrl.observe_quota(
        &req,
        a,
        agy_exhausted(),
        QuotaUpdateKind::AuthoritativeFull,
        true,
    )
    .await
    .unwrap();
    runtime.on_antigravity_door_crashed(a, spec.epoch).unwrap();
    drop(first);
    f.clock.advance(Duration::from_secs(1)).unwrap();
    // Quota blocks warm turns. An ordinary restore retains the pin and reports exhaustion.
    assert!(matches!(
        runtime.acquire_cache_warm_pin(&req, one).await,
        Err(HarnessAccountsError::Controller(ControllerError::Pinned(error)))
            if error.profile_id == a && error.reason == ProfileIneligibilityReason::OrdinaryUsageDisallowed
    ));
    assert_eq!(f.pins.pinned_profile(one).await.unwrap(), Some(a));
    let (restored, restart, _restored) = runtime
        .restore_pinned_antigravity_session(&req, one)
        .await
        .unwrap();
    assert_eq!(restored, a);
    assert!(restart.epoch > spec.epoch);
    assert_eq!(
        restart.mode,
        LaunchMode::RestorePinned {
            session: one.clone()
        }
    );
    runtime.confirm_antigravity_launch(one, &restart).unwrap();
    assert!(matches!(
        hooks.0.lock().unwrap().last(),
        Some(AccountRouterHookEvent::SessionPinnedAccountExhausted {
            profile_id, session, harness: AccountHarnessKind::Antigravity,
            reason: ProfileIneligibilityReason::OrdinaryUsageDisallowed,
            failover_headroom_available: true,
            reset_at_ms: Some(200_100), time_until_reset_ms: Some(199_000), ..
        }) if *profile_id == a && session == one
    ));
    assert_eq!(f.pins.pinned_profile(one).await.unwrap(), Some(a));
    let (second, second_spec, _second) = runtime
        .select_and_pin_antigravity_session(&req, two, Some(a))
        .await
        .unwrap();
    runtime
        .confirm_antigravity_launch(two, &second_spec)
        .unwrap();
    assert_eq!(second, b);
    assert_ne!(second_spec.profile_home, spec.profile_home);
    ctrl.observe_quota(
        &req,
        b,
        agy_exhausted(),
        QuotaUpdateKind::AuthoritativeFull,
        true,
    )
    .await
    .unwrap();
    let refused = runtime
        .select_and_pin_antigravity_session(&req, three, None)
        .await;
    assert!(matches!(refused, Err(HarnessAccountsError::Exhausted(_))));
    assert_eq!(f.pins.pinned_profile(three).await.unwrap(), None);
    let events = hooks.0.lock().unwrap().clone();
    assert!(events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::AccountFailoverTriggered { from_profile_id, to_profile_id, harness, .. }
            if *from_profile_id == a && *to_profile_id == b
                && *harness == AccountHarnessKind::Antigravity)));
    assert!(events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::AllAccountsExhausted { scope, earliest_reset_at_ms, time_until_earliest_reset_ms, .. }
            if scope.harness == AccountHarnessKind::Antigravity
                && *earliest_reset_at_ms == Some(200_100)
                && *time_until_earliest_reset_ms == Some(199_000))));
    assert!(!events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::AccountFailoverTriggered { to_profile_id, .. }
            if *to_profile_id == key(5) || *to_profile_id == key(6))));
}

#[tokio::test]
async fn an_antigravity_crash_fences_prompts_until_the_pinned_profile_restores() {
    let f = antigravity_fixture().await;
    let runtime = f.runtime(Arc::new(Events::default())).await;
    runtime
        .controller()
        .store()
        .save_profile(&f.profile(3))
        .await
        .unwrap();
    let session = f.record("crash", None).await;
    let sessions = [session.clone()];
    let req = f.request(&sessions);
    let (a, spec, guard) = runtime
        .select_and_pin_antigravity_session(&req, &session, None)
        .await
        .unwrap();
    assert!(
        runtime
            .validate_antigravity_prompt_dispatch(&session, a, spec.epoch)
            .is_err()
    );
    runtime.confirm_antigravity_launch(&session, &spec).unwrap();
    runtime
        .validate_antigravity_prompt_dispatch(&session, a, spec.epoch)
        .unwrap();
    drop(
        runtime
            .acquire_cache_warm_pin(&req, &session)
            .await
            .unwrap(),
    );
    runtime.on_antigravity_door_crashed(a, spec.epoch).unwrap();
    drop(guard);
    assert!(
        runtime
            .validate_antigravity_prompt_dispatch(&session, a, spec.epoch)
            .is_err()
    );
    assert!(
        runtime
            .acquire_cache_warm_pin(&req, &session)
            .await
            .is_err()
    );
    // The crash backoff runs on the injected clock.
    assert!(
        runtime
            .restore_pinned_antigravity_session(&req, &session)
            .await
            .is_err()
    );
    f.clock.advance(Duration::from_secs(2)).unwrap();
    let (restored, next, _guard) = runtime
        .restore_pinned_antigravity_session(&req, &session)
        .await
        .unwrap();
    runtime.confirm_antigravity_launch(&session, &next).unwrap();
    assert_eq!(restored, a);
    assert_eq!(
        next.mode,
        LaunchMode::RestorePinned {
            session: session.clone()
        }
    );
    assert_eq!(next.profile_home, spec.profile_home);
    assert!(next.epoch > spec.epoch);
    runtime
        .validate_antigravity_prompt_dispatch(&session, a, next.epoch)
        .unwrap();
    for (id, epoch) in [(a, spec.epoch), (key(4), next.epoch)] {
        assert!(
            runtime
                .validate_antigravity_prompt_dispatch(&session, id, epoch)
                .is_err()
        );
    }
    drop(
        runtime
            .acquire_cache_warm_pin(&req, &session)
            .await
            .unwrap(),
    );
}

#[tokio::test]
async fn a_cold_host_restores_the_durable_antigravity_pin_and_never_reselects() {
    let f = antigravity_fixture().await;
    let session = f.record("cold", None).await;
    let sessions = [session.clone()];
    let req = f.request(&sessions);
    let first = {
        let runtime = f.runtime(Arc::new(Events::default())).await;
        runtime
            .controller()
            .store()
            .save_profile(&f.profile(3))
            .await
            .unwrap();
        let (_, spec, _guard) = runtime
            .select_and_pin_antigravity_session(&req, &session, None)
            .await
            .unwrap();
        runtime.confirm_antigravity_launch(&session, &spec).unwrap();
        spec
    };
    let runtime = f.runtime(Arc::new(Events::default())).await;
    runtime
        .controller()
        .store()
        .save_profile(&f.profile(4))
        .await
        .unwrap();
    let (id, spec, guard) = runtime
        .restore_pinned_antigravity_session(&req, &session)
        .await
        .unwrap();
    runtime.confirm_antigravity_launch(&session, &spec).unwrap();
    drop(guard);
    assert_eq!(id, key(3));
    assert_eq!(spec.profile_home, first.profile_home);
    assert_eq!(
        spec.mode,
        LaunchMode::RestorePinned {
            session: session.clone()
        }
    );
    runtime
        .controller()
        .set_admin_status(key(3), ProfileAdminStatus::Disabled)
        .await
        .unwrap();
    drop(runtime);
    let cold = f.runtime(Arc::new(Events::default())).await;
    assert_eq!(cold.antigravity_door_state(id).unwrap(), None);
    assert!(matches!(
        cold.restore_pinned_antigravity_session(&req, &session).await,
        Err(HarnessAccountsError::Controller(ControllerError::Pinned(error)))
            if error.profile_id == id && error.reason == ProfileIneligibilityReason::Disabled
    ));
    assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(key(3)));
}

#[tokio::test]
async fn personal_antigravity_profiles_refuse_other_people_on_create_and_restore() {
    let f = antigravity_fixture().await;
    let runtime = f.runtime(Arc::new(Events::default())).await;
    runtime
        .controller()
        .store()
        .save_profile(&f.profile(3))
        .await
        .unwrap();
    let session = f.record("owned", None).await;
    let sessions = [session.clone()];
    let (a, spec, guard) = runtime
        .select_and_pin_antigravity_session(&f.request(&sessions), &session, None)
        .await
        .unwrap();
    runtime.confirm_antigravity_launch(&session, &spec).unwrap();
    assert_eq!(a, key(3));
    let intruder_session = f.record("intruder-create", None).await;
    let intruder: PersonId = String::from(key(9)).parse().unwrap();
    let foreign_scope = ExhaustionScope {
        eligibility: CredentialClass::Personal {
            owner_person_id: intruder.clone(),
        },
        ..f.scope.clone()
    };
    for scope in [&foreign_scope, &f.scope] {
        let req = PoolRequest {
            scope,
            requester: &intruder,
            limit_id: None,
            active_sessions: &sessions,
        };
        assert_eq!(
            f.pins.pinned_profile(&intruder_session).await.unwrap(),
            None
        );
        let refused = runtime
            .select_and_pin_antigravity_session(&req, &intruder_session, None)
            .await;
        if scope == &foreign_scope {
            // The intruder's own pool contains no profiles.
            assert!(matches!(refused, Err(HarnessAccountsError::Exhausted(_))));
        } else {
            assert!(matches!(
                refused,
                Err(HarnessAccountsError::Controller(
                    ControllerError::OutsideScope
                ))
            ));
        }
        assert_eq!(
            f.pins.pinned_profile(&intruder_session).await.unwrap(),
            None
        );
    }
    let sibling = f.record("owner-create", None).await;
    let (selected, sibling_spec, sibling_guard) = runtime
        .select_and_pin_antigravity_session(&f.request(&sessions), &sibling, None)
        .await
        .unwrap();
    assert_eq!(selected, a);
    runtime
        .confirm_antigravity_launch(&sibling, &sibling_spec)
        .unwrap();
    assert_eq!(f.pins.pinned_profile(&sibling).await.unwrap(), Some(a));
    // A Claude-scoped request never reaches the Antigravity door.
    let mut claude_scope = f.scope.clone();
    claude_scope.harness = AccountHarnessKind::Claude;
    let req = PoolRequest {
        scope: &claude_scope,
        requester: &f.owner,
        limit_id: None,
        active_sessions: &sessions,
    };
    assert!(matches!(
        runtime
            .select_and_pin_antigravity_session(&req, &session, None)
            .await,
        Err(HarnessAccountsError::AntigravityAdapter(
            AntigravityAdapterError::WrongHarness
        ))
    ));
    drop((guard, sibling_guard));
    drop(runtime);
    let cold = f.runtime(Arc::new(Events::default())).await;
    for scope in [&foreign_scope, &f.scope] {
        let req = PoolRequest {
            scope,
            requester: &intruder,
            limit_id: None,
            active_sessions: &sessions,
        };
        assert_eq!(cold.antigravity_door_state(a).unwrap(), None);
        assert!(matches!(
            cold.restore_pinned_antigravity_session(&req, &session)
                .await,
            Err(HarnessAccountsError::Controller(
                ControllerError::OutsideScope
            ))
        ));
        assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(a));
    }
    let (restored, restored_spec, _guard) = cold
        .restore_pinned_antigravity_session(&f.request(&sessions), &session)
        .await
        .unwrap();
    assert_eq!(restored, a);
    assert_eq!(
        restored_spec.mode,
        LaunchMode::RestorePinned {
            session: session.clone()
        }
    );
    cold.confirm_antigravity_launch(&session, &restored_spec)
        .unwrap();
    cold.validate_antigravity_prompt_dispatch(&session, a, restored_spec.epoch)
        .unwrap();
    assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(a));
}

#[tokio::test]
async fn the_warm_gate_follows_the_antigravity_door_fence() {
    use codex_router_host::WarmAccountPinGate;
    let f = antigravity_fixture().await;
    let runtime = f.runtime(Arc::new(Events::default())).await;
    let session = f.record("warm", None).await;
    let target = f
        .store
        .lock()
        .await
        .session_target(&session.session_id)
        .await
        .unwrap()
        .unwrap();
    let ctrl = runtime.controller();
    ctrl.store().save_profile(&f.profile(3)).await.unwrap();
    assert!(runtime.acquire_warm_pin(&target).await.unwrap().is_none());
    let (id, spec, active) = runtime
        .select_and_pin_antigravity_session(&f.request(&[]), &session, None)
        .await
        .unwrap();
    runtime.confirm_antigravity_launch(&session, &spec).unwrap();
    let before = ctrl.load_snapshot_for(id).unwrap();
    drop(runtime.acquire_warm_pin(&target).await.unwrap().unwrap());
    assert_eq!(ctrl.load_snapshot_for(id).unwrap(), before);
    runtime.on_antigravity_door_crashed(id, spec.epoch).unwrap();
    drop(active);
    assert!(runtime.acquire_warm_pin(&target).await.is_err());
    f.clock.advance(Duration::from_secs(2)).unwrap();
    let sessions = [session.clone()];
    let (_, restored, _restored) = runtime
        .restore_pinned_antigravity_session(&f.request(&sessions), &session)
        .await
        .unwrap();
    runtime
        .confirm_antigravity_launch(&session, &restored)
        .unwrap();
    drop(runtime.acquire_warm_pin(&target).await.unwrap().unwrap());
    assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(id));
}

#[tokio::test]
async fn the_host_registry_dispatches_all_five_harnesses_and_rejects_default_homes() {
    let f = antigravity_fixture().await;
    let captured = Arc::new(std::sync::Mutex::new(None));
    let runtime = HarnessAccountsRuntime::compose_with_cli_paths(
        &f.root,
        &f.default_homes(),
        f.clock.clone(),
        f.pins.clone(),
        Arc::new(Events::default()),
        |adapters| {
            let registry = HostAccountAdapterRegistry::new(adapters);
            *captured.lock().unwrap() = Some(registry.clone());
            registry
        },
        managed_profiles::fixture_cli_paths(&f),
    )
    .await
    .unwrap();
    let registry = captured.lock().unwrap().clone().unwrap();
    let mut commercial = f.profile(3);
    commercial.credential = CredentialClass::OrgCommercial {
        organization_id: "fixture-org".into(),
        workspace_id: String::from(key(8)).parse().unwrap(),
    };
    // Held vault seam: commercial Antigravity and Claude profiles are unavailable, never
    // served from an ambient key.
    for harness in [AccountHarnessKind::Antigravity, AccountHarnessKind::Claude] {
        let mut profile = commercial.clone();
        profile.harness = harness;
        let status = registry.runtime_status(&profile).await.unwrap();
        assert!(
            matches!(status.principal, PrincipalHealth::Unavailable),
            "{harness:?}"
        );
        assert!(matches!(
            registry.initial_quota(&profile).await,
            Err(AdapterPortError::Unavailable)
        ));
    }
    let mut codex = f.profile(4);
    codex.harness = AccountHarnessKind::Codex;
    assert!(matches!(
        registry.runtime_status(&codex).await,
        Err(AdapterPortError::Unavailable)
    ));
    let mut grok = managed_profiles::enrolled(&f, 5);
    grok.harness = AccountHarnessKind::GrokBuild;
    let mut cursor = managed_profiles::enrolled(&f, 6);
    cursor.harness = AccountHarnessKind::Cursor;
    for profile in [&grok, &cursor] {
        let status = registry.runtime_status(profile).await.unwrap();
        assert!(
            matches!(status.principal, PrincipalHealth::Authenticated),
            "{:?}",
            profile.harness
        );
    }
    assert_eq!(
        registry.initial_quota(&grok).await.unwrap().windows,
        vec![QuotaWindow::from_minutes(10080, 10, None).unwrap()]
    );
    assert!(matches!(
        registry.initial_quota(&cursor).await,
        Err(AdapterPortError::NotSupported)
    ));
    for harness in [
        AccountHarnessKind::Codex,
        AccountHarnessKind::Claude,
        AccountHarnessKind::Antigravity,
        AccountHarnessKind::GrokBuild,
        AccountHarnessKind::Cursor,
    ] {
        let mut default_home = f.profile(7);
        default_home.harness = harness;
        default_home.home = ProfileHomeKind::DefaultHome;
        assert!(matches!(
            registry.runtime_status(&default_home).await,
            Err(AdapterPortError::NotSupported)
        ));
        assert!(matches!(
            registry.initial_quota(&default_home).await,
            Err(AdapterPortError::NotSupported)
        ));
    }
    assert!(!f.root.join(".gemini").exists());
    drop(runtime);
}
