//! Claude sessions through the real worker pool: sticky pins, same-provider failover and
//! recovery, and registry dispatch.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use codex_router_host::HostAccountAdapterRegistry;
use std::os::unix::fs::MetadataExt;

async fn claude_fixture() -> Fixture {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Claude;
    f
}

/// What the Claude ACP adapter forwards on a `usage_update` when the SDK reports a
/// rejected weekly window; it resets at 201 s (201_000 ms).
const WEEKLY_REJECTION: &str = r#"{"_meta":{"_claude/rateLimit":{"status":"rejected","resetsAt":201,"rateLimitType":"seven_day","utilization":1.0}}}"#;

fn exhausted_window_events(events: &[AccountRouterHookEvent]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, AccountRouterHookEvent::AllAccountsExhausted { .. }))
        .count()
}

#[tokio::test]
async fn claude_failover_is_sticky_per_session_and_stays_on_the_provider() {
    let f = claude_fixture().await;
    let hooks = Arc::new(Events::default());
    let runtime = Arc::new(f.runtime(hooks.clone()).await);
    let pool = f.pool(&runtime);
    let ctrl = runtime.controller();
    let store = ctrl.store();
    store.save_profile(&f.profile(3)).await.unwrap();
    store.save_profile(&f.profile(4)).await.unwrap();
    let mut codex = f.profile(5);
    codex.harness = AccountHarnessKind::Codex;
    store.save_profile(&codex).await.unwrap();
    let sessions = [
        f.record("one", None).await,
        f.record("two", None).await,
        f.record("three", None).await,
    ];
    let [one, two, three] = &sessions;
    let first = pool.create(one).await.unwrap();
    let a = first.profile;
    let spec = first.launch.claude().unwrap();
    assert!(a == key(3) || a == key(4));
    let b = if a == key(3) { key(4) } else { key(3) };
    assert_eq!(spec.mode, LaunchMode::Create);
    let expected = f
        .root
        .join("accounts/claude")
        .join(String::from(a))
        .join("config");
    assert_eq!(spec.config_dir, expected);
    assert_eq!(
        std::fs::symlink_metadata(&expected).unwrap().mode() & 0o7777,
        0o700
    );
    assert_eq!(spec.override_value("CLAUDE_CONFIG_DIR"), expected.to_str());
    assert_eq!(spec.auth_method, HarnessAuthMethod::OAuth);
    for name in [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_CUSTOM_HEADERS",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST",
    ] {
        assert_eq!(spec.override_value(name), None, "{name}");
    }
    runtime
        .observe_claude_usage_update(&f.owner, one, WEEKLY_REJECTION)
        .await
        .unwrap();
    // Used up, the account keeps its session: nothing moves it to the other one.
    pool.program_exits(&first);
    let loaded = after_the_crash_pause(&f.clock, pool.load(one)).await;
    assert_eq!(loaded.unwrap().profile, a);
    assert_eq!(f.pins.pinned_profile(one).await.unwrap(), Some(a));
    let second = pool.create(two).await.unwrap();
    assert_eq!(second.profile, b);
    let second_spec = second.launch.claude().unwrap();
    assert_ne!(second_spec.config_dir, spec.config_dir);
    runtime
        .observe_claude_usage_update(&f.owner, two, WEEKLY_REJECTION)
        .await
        .unwrap();
    assert!(pool.create(three).await.is_err());
    assert_eq!(f.pins.pinned_profile(three).await.unwrap(), None);
    let events = hooks.0.lock().unwrap().clone();
    assert!(events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::SessionPinnedAccountExhausted { profile_id, session, harness, .. }
            if *profile_id == a && session == one && *harness == AccountHarnessKind::Claude)));
    assert!(events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::AccountFailoverTriggered { from_profile_id, to_profile_id, harness, .. }
            if *from_profile_id == a && *to_profile_id == b && *harness == AccountHarnessKind::Claude)));
    assert!(!events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::AccountFailoverTriggered { to_profile_id, .. } if *to_profile_id == key(5))));
    assert!(exhausted_window_events(&events) >= 1);
    assert!(events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::AllAccountsExhausted { scope, earliest_reset_at_ms, time_until_earliest_reset_ms, .. }
            if scope.harness == AccountHarnessKind::Claude
                && *earliest_reset_at_ms == Some(201_000)
                && *time_until_earliest_reset_ms == Some(199_900))));
    // Claude has no full usage read, so recovery comes from the reset instant alone:
    // one millisecond before it the pool stays exhausted, at it a session lands again.
    let recovered = |events: &[AccountRouterHookEvent]| {
        events.iter().any(|event| {
            matches!(event, AccountRouterHookEvent::PoolRecovered { scope, observed_at_ms, .. }
                if scope.harness == AccountHarnessKind::Claude && *observed_at_ms == 201_000)
        })
    };
    f.clock.advance(Duration::from_millis(199_899)).unwrap();
    assert!(pool.create(three).await.is_err());
    assert_eq!(f.pins.pinned_profile(three).await.unwrap(), None);
    assert!(!recovered(&hooks.0.lock().unwrap()));
    f.clock.advance(Duration::from_millis(1)).unwrap();
    let back = pool.create(three).await.unwrap().profile;
    assert!(back == a || back == b);
    assert_eq!(f.pins.pinned_profile(three).await.unwrap(), Some(back));
    assert!(recovered(&hooks.0.lock().unwrap()));
}

#[tokio::test]
async fn the_host_registry_dispatches_codex_claude_and_antigravity() {
    let f = claude_fixture().await;
    let captured = Arc::new(std::sync::Mutex::new(None));
    let runtime = HarnessAccountsRuntime::compose(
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
    )
    .await
    .unwrap();
    let registry = captured.lock().unwrap().clone().unwrap();
    let claude = AccountProfile {
        auth_method: HarnessAuthMethod::SetupToken,
        ..f.profile(3)
    };
    let status = registry.runtime_status(&claude).await.unwrap();
    assert!(matches!(status.principal, PrincipalHealth::SignedOut));
    assert!(matches!(
        registry.initial_quota(&claude).await,
        Err(AdapterPortError::Unavailable)
    ));
    let mut codex = f.profile(4);
    codex.harness = AccountHarnessKind::Codex;
    // It has no login, which needs no server to be seen.
    let status = registry.runtime_status(&codex).await.unwrap();
    assert!(matches!(status.principal, PrincipalHealth::SignedOut));
    let antigravity = AccountProfile {
        auth_method: HarnessAuthMethod::ApiKey,
        harness: AccountHarnessKind::Antigravity,
        ..f.profile(5)
    };
    let status = registry.runtime_status(&antigravity).await.unwrap();
    assert!(matches!(status.principal, PrincipalHealth::SignedOut));
    assert!(matches!(
        registry.initial_quota(&antigravity).await,
        Err(AdapterPortError::Unavailable)
    ));
    let invalid = AccountProfile {
        auth_method: HarnessAuthMethod::SetupToken,
        ..antigravity
    };
    assert!(matches!(
        registry.runtime_status(&invalid).await,
        Err(AdapterPortError::NotSupported)
    ));
    drop(runtime);
}
