//! Claude sessions through the shared controller: sticky pins, same-provider failover,
//! crash fencing, cold restore, cross-person refusal and two-harness dispatch.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use codex_router_host::{HarnessAccountsError, HostAccountAdapterRegistry};
use std::os::unix::fs::MetadataExt;

async fn claude_fixture() -> Fixture {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Claude;
    f
}

/// What the Claude ACP adapter forwards under `_claude/rateLimit` when the SDK
/// reports a rejected weekly window; it resets at 201 s (201_000 ms).
const WEEKLY_REJECTION: &[u8] =
    br#"{"status":"rejected","resetsAt":201,"rateLimitType":"seven_day","utilization":1.0}"#;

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
    let runtime = f.runtime(hooks.clone()).await;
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
    let req = f.request(&sessions);
    let (a, spec, _first) = runtime
        .select_and_pin_claude_session(&req, one, None)
        .await
        .unwrap();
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
        .record_claude_rate_limit_response(&req, a, WEEKLY_REJECTION)
        .await
        .unwrap();
    assert!(
        runtime
            .restore_pinned_claude_session(&req, one)
            .await
            .is_err()
    );
    assert_eq!(f.pins.pinned_profile(one).await.unwrap(), Some(a));
    let (second, second_spec, _second) = runtime
        .select_and_pin_claude_session(&req, two, Some(a))
        .await
        .unwrap();
    assert_eq!(second, b);
    assert_ne!(second_spec.config_dir, spec.config_dir);
    runtime
        .record_claude_rate_limit_response(&req, b, WEEKLY_REJECTION)
        .await
        .unwrap();
    let refused = runtime
        .select_and_pin_claude_session(&req, three, None)
        .await;
    assert!(
        matches!(refused, Err(HarnessAccountsError::SelectionRefused { ref reason, .. }) if matches!(reason.as_ref(), switchboard_account_controller::SelectionError::Exhausted(_)))
    );
    assert_eq!(f.pins.pinned_profile(three).await.unwrap(), None);
    let events = hooks.0.lock().unwrap().clone();
    assert!(events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::SessionPinnedAccountExhausted { profile_id, session, harness, .. }
            if *profile_id == a && session == one && *harness == AccountHarnessKind::Claude)));
    assert!(events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::AccountFailoverTriggered { from_profile_id, to_profile_id, harness, .. }
            if *from_profile_id == a && *to_profile_id == b && *harness == AccountHarnessKind::Claude)));
    assert!(exhausted_window_events(&events) >= 1);
    assert!(events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::AllAccountsExhausted { scope, earliest_reset_at_ms, time_until_earliest_reset_ms, .. }
            if scope.harness == AccountHarnessKind::Claude
                && *earliest_reset_at_ms == Some(201_000)
                && *time_until_earliest_reset_ms == Some(200_900))));
    assert!(!events.iter().any(|event| matches!(event,
        AccountRouterHookEvent::AccountFailoverTriggered { to_profile_id, .. } if *to_profile_id == key(5))));
    // Claude has no full usage read, so recovery comes from the reset instant alone:
    // one millisecond before it the pool stays exhausted, at it a session lands again.
    let recovered = |events: &[AccountRouterHookEvent]| {
        events.iter().any(|event| {
            matches!(event, AccountRouterHookEvent::PoolRecovered { scope, observed_at_ms, .. }
                if scope.harness == AccountHarnessKind::Claude && *observed_at_ms == 201_000)
        })
    };
    f.clock.advance(Duration::from_millis(200_899)).unwrap();
    assert!(matches!(
        runtime
            .select_and_pin_claude_session(&req, three, None)
            .await,
        Err(HarnessAccountsError::SelectionRefused { ref reason, .. }) if matches!(reason.as_ref(), switchboard_account_controller::SelectionError::Exhausted(_))
    ));
    assert_eq!(f.pins.pinned_profile(three).await.unwrap(), None);
    assert!(!recovered(&hooks.0.lock().unwrap()));
    f.clock.advance(Duration::from_millis(1)).unwrap();
    let (back, _, _third) = runtime
        .select_and_pin_claude_session(&req, three, None)
        .await
        .unwrap();
    assert!(back == a || back == b);
    assert_eq!(f.pins.pinned_profile(three).await.unwrap(), Some(back));
    assert!(recovered(&hooks.0.lock().unwrap()));
}

#[tokio::test]
async fn a_claude_crash_fences_prompts_until_the_pinned_profile_restores() {
    let f = claude_fixture().await;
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
        .select_and_pin_claude_session(&req, &session, None)
        .await
        .unwrap();
    assert!(
        runtime
            .validate_claude_prompt_dispatch(&session, a, spec.epoch)
            .is_err(),
        "a prepared launch must not dispatch before its worker confirms"
    );
    assert!(
        runtime
            .acquire_cache_warm_pin(&req, &session)
            .await
            .is_err()
    );
    runtime.confirm_claude_launch(&session, &spec).unwrap();
    runtime
        .validate_claude_prompt_dispatch(&session, a, spec.epoch)
        .unwrap();
    drop(
        runtime
            .acquire_cache_warm_pin(&req, &session)
            .await
            .unwrap(),
    );
    runtime.on_claude_door_crashed(a, spec.epoch).unwrap();
    drop(guard);
    assert!(
        runtime
            .validate_claude_prompt_dispatch(&session, a, spec.epoch)
            .is_err()
    );
    assert!(
        runtime
            .acquire_cache_warm_pin(&req, &session)
            .await
            .is_err()
    );
    assert!(
        runtime
            .restore_pinned_claude_session(&req, &session)
            .await
            .is_err()
    );
    f.clock.advance(Duration::from_secs(2)).unwrap();
    let (restored, next, _guard) = runtime
        .restore_pinned_claude_session(&req, &session)
        .await
        .unwrap();
    assert_eq!(restored, a);
    assert_eq!(
        next.mode,
        LaunchMode::RestorePinned {
            session: session.clone()
        }
    );
    assert_eq!(next.config_dir, spec.config_dir);
    assert!(next.epoch > spec.epoch);
    assert!(
        runtime
            .validate_claude_prompt_dispatch(&session, a, next.epoch)
            .is_err()
    );
    runtime.confirm_claude_launch(&session, &next).unwrap();
    runtime
        .validate_claude_prompt_dispatch(&session, a, next.epoch)
        .unwrap();
    assert!(
        runtime
            .validate_claude_prompt_dispatch(&session, a, spec.epoch)
            .is_err()
    );
    assert!(
        runtime
            .validate_claude_prompt_dispatch(&session, key(4), next.epoch)
            .is_err()
    );
    drop(
        runtime
            .acquire_cache_warm_pin(&req, &session)
            .await
            .unwrap(),
    );
}

#[tokio::test]
async fn a_cold_host_restores_the_durable_pin_and_never_reselects() {
    let f = claude_fixture().await;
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
        runtime
            .select_and_pin_claude_session(&req, &session, None)
            .await
            .unwrap()
            .1
    };
    let runtime = f.runtime(Arc::new(Events::default())).await;
    runtime
        .controller()
        .store()
        .save_profile(&f.profile(4))
        .await
        .unwrap();
    let (id, spec, guard) = runtime
        .restore_pinned_claude_session(&req, &session)
        .await
        .unwrap();
    drop(guard);
    assert_eq!(id, key(3));
    assert_eq!(spec.config_dir, first.config_dir);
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
    assert!(
        runtime
            .restore_pinned_claude_session(&req, &session)
            .await
            .is_err()
    );
    assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(key(3)));
}

#[tokio::test]
async fn personal_claude_profiles_refuse_other_people_on_create_and_restore() {
    let f = claude_fixture().await;
    let runtime = f.runtime(Arc::new(Events::default())).await;
    runtime
        .controller()
        .store()
        .save_profile(&f.profile(3))
        .await
        .unwrap();
    let session = f.record("owned", None).await;
    let sessions = [session.clone()];
    let (a, _, _guard) = runtime
        .select_and_pin_claude_session(&f.request(&sessions), &session, None)
        .await
        .unwrap();
    let intruder: PersonId = String::from(key(9)).parse().unwrap();
    let foreign_scope = ExhaustionScope {
        owner_person_id: intruder.clone(),
        ..f.scope.clone()
    };
    for scope in [&foreign_scope, &f.scope] {
        let req = PoolRequest {
            scope,
            requester: &intruder,
            limit_id: None,
            active_sessions: &sessions,
        };
        assert!(
            runtime
                .select_and_pin_claude_session(&req, &session, None)
                .await
                .is_err()
        );
        assert!(
            runtime
                .restore_pinned_claude_session(&req, &session)
                .await
                .is_err()
        );
    }
    assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(a));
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
    assert!(matches!(
        registry.runtime_status(&codex).await,
        Err(AdapterPortError::Unavailable)
    ));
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
