//! A profile pins only onto a session of its own harness, and selection sees each
//! Claude door's real liveness and crash backoff through the Host registry.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use codex_router_host::{HarnessAccountsError, HostAccountAdapterRegistry};

fn refused_as_wrong_provider<T>(result: Result<T, HarnessAccountsError>) -> bool {
    matches!(
        result,
        Err(HarnessAccountsError::Port(AdapterPortError::NotSupported))
    )
}

#[tokio::test]
async fn a_claude_profile_never_pins_onto_a_codex_session() {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Claude;
    let runtime = f.runtime(Arc::new(Events::default())).await;
    runtime
        .controller()
        .store()
        .save_profile(&f.profile(3))
        .await
        .unwrap();
    let codex_session = f.record_on("codex-local", "codex-one", None).await;
    let sessions = [codex_session.clone()];
    let req = f.request(&sessions);
    assert!(refused_as_wrong_provider(
        runtime
            .select_and_pin_claude_session(&req, &codex_session, None)
            .await
    ));
    assert!(refused_as_wrong_provider(
        runtime
            .restore_pinned_claude_session(&req, &codex_session)
            .await
    ));
    assert_eq!(f.pins.pinned_profile(&codex_session).await.unwrap(), None);
    let claude_session = f.record("claude-one", None).await;
    let sessions = [claude_session.clone()];
    let (id, _, _guard) = runtime
        .select_and_pin_claude_session(&f.request(&sessions), &claude_session, None)
        .await
        .unwrap();
    assert_eq!(id, key(3));
}

#[tokio::test]
async fn a_codex_profile_never_pins_onto_a_claude_session_and_a_stray_pin_is_not_honoured() {
    let f = Fixture::new().await;
    let runtime = f.runtime(Arc::new(Events::default())).await;
    let store = runtime.controller().store();
    store.save_profile(&f.profile(3)).await.unwrap();
    let claude_session = f.record_on("claude-local", "claude-one", None).await;
    let sessions = [claude_session.clone()];
    let req = f.request(&sessions);
    assert!(refused_as_wrong_provider(
        runtime
            .select_and_pin_codex_session(&req, &claude_session, None)
            .await
    ));
    assert!(refused_as_wrong_provider(
        runtime
            .restore_pinned_codex_session(&req, &claude_session)
            .await
    ));
    assert_eq!(f.pins.pinned_profile(&claude_session).await.unwrap(), None);
    // The pin port itself refuses the cross-provider write.
    assert_eq!(
        f.pins.pin_if_absent(&claude_session, key(3)).await,
        Err(AdapterPortError::NotSupported)
    );
    // A Codex profile written onto a Claude session by any other path is never used.
    let target = f
        .store
        .lock()
        .await
        .session_target(&claude_session.session_id)
        .await
        .unwrap()
        .unwrap();
    f.store
        .lock()
        .await
        .pin_account_profile_if_absent(&target, key(3).as_uuid())
        .await
        .unwrap();
    assert_eq!(
        f.pins.pinned_profile(&claude_session).await,
        Err(AdapterPortError::NotSupported)
    );
    assert!(
        runtime
            .acquire_cache_warm_pin(&req, &claude_session)
            .await
            .is_err()
    );
    use codex_router_host::WarmAccountPinGate;
    assert!(runtime.acquire_warm_pin(&target).await.is_err());
}

/// Keeps the Host registry's door liveness and cooldown and reports the
/// principal as signed in, so selection depends on the door alone.
struct SignedInDoors(HostAccountAdapterRegistry);
impl AccountAdapterRegistry for SignedInDoors {
    async fn runtime_status(&self, p: &AccountProfile) -> Result<RuntimeStatus, AdapterPortError> {
        Ok(RuntimeStatus {
            principal: PrincipalHealth::Authenticated,
            ..self.0.runtime_status(p).await?
        })
    }
    async fn initial_quota(
        &self,
        _: &AccountProfile,
    ) -> Result<ProfileQuotaHealth, AdapterPortError> {
        Ok(quota(1))
    }
}

#[tokio::test]
async fn a_failed_claude_door_start_backs_the_profile_out_of_selection_until_its_backoff() {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Claude;
    let captured = Arc::new(std::sync::Mutex::new(None));
    let runtime = HarnessAccountsRuntime::compose(
        &f.root,
        &f.root.join("default"),
        &f.root.join(".claude"),
        f.clock.clone(),
        f.pins.clone(),
        Arc::new(Events::default()),
        |adapters| {
            let registry = HostAccountAdapterRegistry::new(adapters);
            *captured.lock().unwrap() = Some(registry.clone());
            SignedInDoors(registry)
        },
    )
    .await
    .unwrap();
    let registry = captured.lock().unwrap().clone().unwrap();
    // A commercial profile with no vault seam: selection succeeds, the launch
    // specification cannot be built, and the door it started fails.
    let mut commercial = f.profile(3);
    commercial.credential = CredentialClass::OrgCommercial {
        organization_id: "fixture-org".into(),
        workspace_id: String::from(key(8)).parse().unwrap(),
    };
    let fresh = registry.runtime_status(&commercial).await.unwrap();
    assert!(fresh.runtime_alive);
    assert_eq!(fresh.cooldown_until_ms, None);
    let mut scope = f.scope.clone();
    scope.eligibility = commercial.credential.clone();
    runtime
        .controller()
        .store()
        .save_profile(&commercial)
        .await
        .unwrap();
    let sessions = [
        f.record("first", None).await,
        f.record("second", None).await,
    ];
    let req = PoolRequest {
        scope: &scope,
        requester: &f.owner,
        limit_id: None,
        active_sessions: &sessions,
    };
    assert!(matches!(
        runtime
            .select_and_pin_claude_session(&req, &sessions[0], None)
            .await,
        Err(HarnessAccountsError::ClaudeAdapter(_))
    ));
    let cooling = registry.runtime_status(&commercial).await.unwrap();
    assert!(!cooling.runtime_alive);
    assert_eq!(cooling.cooldown_until_ms, Some(1_100));
    assert!(matches!(
        runtime
            .select_and_pin_claude_session(&req, &sessions[1], None)
            .await,
        Err(HarnessAccountsError::Exhausted(_))
    ));
    assert_eq!(f.pins.pinned_profile(&sessions[1]).await.unwrap(), None);
    f.clock.advance(Duration::from_secs(1)).unwrap();
    let recovered = registry.runtime_status(&commercial).await.unwrap();
    assert!(recovered.runtime_alive);
    assert_eq!(recovered.cooldown_until_ms, None);
}
