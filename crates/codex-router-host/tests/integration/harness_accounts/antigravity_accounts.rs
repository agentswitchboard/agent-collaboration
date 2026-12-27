//! Antigravity sessions through the real worker pool: sticky pins, strict same-provider
//! failover, exhaustion with time left, and five-harness dispatch.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use antigravity_account_adapter::parse_agy_usage_json;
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
    let runtime = Arc::new(f.runtime(hooks.clone()).await);
    let pool = f.pool(&runtime);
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
    let first = pool.create(one).await.unwrap();
    let a = first.profile;
    let spec = first.launch.antigravity().unwrap();
    assert!(a == key(3) || a == key(4));
    let b = if a == key(3) { key(4) } else { key(3) };
    assert_eq!(spec.mode, LaunchMode::Create);
    let expected = f.root.join("accounts/antigravity").join(String::from(a));
    assert_eq!(spec.profile_home, expected);
    let gemini = expected.join("gemini");
    for dir in [&expected, &gemini, &gemini.join("app-data")] {
        assert_eq!(
            std::fs::symlink_metadata(dir).unwrap().mode() & 0o7777,
            0o700
        );
    }
    assert_eq!(
        spec.arguments,
        [
            "acp",
            "--gemini-dir",
            gemini.to_str().unwrap(),
            "--app-data-dir",
            "app-data"
        ]
    );
    let environment = spec
        .launch_environment(&[], &[("HOME".into(), "/user".into())])
        .unwrap();
    assert!(environment.contains(&("HOME".into(), "/user".into())));
    assert!(environment.contains(&("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "1".into())));
    assert!(environment.iter().all(|(name, _)| name != "GEMINI_API_KEY"));
    assert!(spec.acp_authenticate_params().is_none());
    assert!(gemini.join("config/.migrated").is_file());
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
    pool.program_exits(&first);
    f.clock.advance(Duration::from_secs(1)).unwrap();
    // Quota blocks warm turns. An ordinary load retains the pin and reports exhaustion.
    assert!(matches!(
        runtime.acquire_cache_warm_pin(&req, one).await,
        Err(HarnessAccountsError::Controller(ControllerError::Pinned(error)))
            if error.profile_id == a && error.reason == ProfileIneligibilityReason::OrdinaryUsageDisallowed
    ));
    assert_eq!(f.pins.pinned_profile(one).await.unwrap(), Some(a));
    let restart = pool.load(one).await.unwrap();
    assert_eq!(restart.profile, a);
    assert!(restart.launch.epoch() > spec.epoch);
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
    let second = pool.create(two).await.unwrap();
    assert_eq!(second.profile, b);
    let second_spec = second.launch.antigravity().unwrap();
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
    assert!(pool.create(three).await.is_err());
    assert_eq!(f.pins.pinned_profile(three).await.unwrap(), None);
    let events = hooks.0.lock().unwrap().clone();
    assert!(events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::AccountFailoverTriggered { from_profile_id, to_profile_id, harness, .. }
            if *from_profile_id == a && *to_profile_id == b
                && *harness == AccountHarnessKind::Antigravity)));
    assert!(!events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::AccountFailoverTriggered { to_profile_id, .. }
            if *to_profile_id == key(5) || *to_profile_id == key(6))));
    assert!(events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::AllAccountsExhausted { scope, earliest_reset_at_ms, time_until_earliest_reset_ms, .. }
            if scope.harness == AccountHarnessKind::Antigravity
                && *earliest_reset_at_ms == Some(200_100)
                && *time_until_earliest_reset_ms == Some(199_000))));
}

#[tokio::test]
async fn the_host_registry_probes_five_adapters_without_falling_back_to_ambient_keys() {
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
    // Neither provider may report a missing local API key as a valid login.
    for (seed, harness) in [
        (3, AccountHarnessKind::Antigravity),
        (7, AccountHarnessKind::Claude),
    ] {
        let profile = AccountProfile {
            auth_method: HarnessAuthMethod::ApiKey,
            harness,
            ..f.profile(seed)
        };
        let status = registry.runtime_status(&profile).await.unwrap();
        assert!(
            matches!(status.principal, PrincipalHealth::SignedOut),
            "{harness:?}"
        );
        assert!(matches!(
            registry.initial_quota(&profile).await,
            Err(AdapterPortError::Unavailable)
        ));
    }
    let mut codex = f.profile(4);
    codex.harness = AccountHarnessKind::Codex;
    // It has no login, which needs no server to be seen.
    let status = registry.runtime_status(&codex).await.unwrap();
    assert!(matches!(status.principal, PrincipalHealth::SignedOut));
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
    for home in [
        f.default_homes().codex,
        f.default_homes().claude,
        f.default_homes().gemini,
    ] {
        assert!(!home.exists(), "a probe wrote to the default home");
    }
    drop(runtime);
}
