#![deny(clippy::wildcard_enum_match_arm)]
#![expect(
    clippy::unwrap_used,
    reason = "Fixture setup and port assertions abort on unexpected errors."
)]
use codex_router_host::{
    AccountPoolForTest, CollaborationRuntime, CollaborationRuntimeInputs, HarnessAccountsRuntime,
    HarnessDefaultHomes, LaunchForTest, ProgramForTest, ProviderSessionAccountPinStore,
};
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use router_clock::ManualClock;
use std::{os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc, time::Duration};
use switchboard_account_contracts::*;
use switchboard_account_controller::*;
use switchboard_account_store::HARNESS_ACCOUNTS_DATABASE;
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;
use workspace_ids::SessionRef;
mod antigravity_accounts;
mod antigravity_launch_environment;
mod antigravity_provider_binding;
mod antigravity_session_life;
mod both_harnesses;
mod claude_accounts;
mod claude_launch_environment;
mod claude_live_exhaustion;
mod claude_provider_binding;
mod claude_session_life;
mod claude_startup;
mod claude_usage_notice;
mod closed_sessions;
mod concurrent_creates;
mod cursor_startup;
mod delivery;
mod five_harness_conformance;
mod interrupted_creates;
mod legacy_failure_modes;
mod managed_account_sessions;
mod managed_profiles;
mod managed_starts;
mod older_sessions;
mod warm_scope;

/// A worker can answer on a later scheduler turn. The runner bounds a stalled case.
async fn wait_for_account_state(description: &str, mut reached: impl AsyncFnMut() -> bool) {
    eprintln!("waiting for: {description}");
    while !reached().await {
        tokio::task::yield_now().await;
    }
}

/// A load or create that waits out the one second pause after a crash.
async fn after_the_crash_pause<T>(clock: &ManualClock, work: impl Future<Output = T>) -> T {
    use router_clock::RuntimeClock as _;
    let pause_ends = clock.monotonic_now() + Duration::from_secs(1);
    tokio::pin!(work);
    tokio::select! {
        biased;
        _ = &mut work => panic!("it did not wait for the pause"),
        () = clock.not_due_check_now(pause_ends) => {}
    }
    clock.advance(Duration::from_secs(1)).unwrap();
    work.await
}

fn key(value: u8) -> AccountProfileId {
    AccountProfileId::new_v7(1, [value; 10])
}
fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp_millis(100).unwrap(),
    ))
}
fn isolated() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().to_path_buf();
    (dir, root)
}

/// Record only the named fixture signals. The full ambient environment can
/// contain unrelated user credentials and must never be written to a test log.
fn environment_recorder(path: &std::path::Path, names: &[&str]) -> String {
    use std::fmt::Write;
    let mut script = String::from("{\n");
    for name in names {
        writeln!(
            script,
            r#"if [ "${{{name}+set}}" ]; then printf '%s=%s\000' '{name}' "${name}"; fi"#
        )
        .unwrap();
    }
    writeln!(script, "}} > '{}'", path.display()).unwrap();
    script
}

fn recorded_environment(path: &std::path::Path) -> Option<Vec<(String, String)>> {
    if !path.try_exists().unwrap() {
        return None;
    }
    let bytes = std::fs::read(path).unwrap();
    Some(
        bytes
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let (name, value) = std::str::from_utf8(entry).unwrap().split_once('=').unwrap();
                (name.to_owned(), value.to_owned())
            })
            .collect(),
    )
}

#[tokio::test]
async fn only_opt_in_composes_account_storage() {
    for enabled in [false, true] {
        let (root_dir, _) = isolated();
        let root = root_dir.path().canonicalize().unwrap();
        let (service, _) = isolated();
        let directory = service.path().to_owned();
        let runtime = CollaborationRuntime::start_with_harness_accounts(
            CollaborationRuntimeInputs {
                mcp_stdio_bridge: None,
                directory,
                codex_home: root.join("codex"),
                backend_socket: root.join("backend.sock"),
                mcp_bind: "127.0.0.1:0".parse().unwrap(),
                native_schema: None,
                peer_registry_directory: Some(root.join("peers")),
                remote_control_server_name: None,
                owner_human_id: None,
            },
            clock(),
            enabled.then(|| root.clone()),
        )
        .await
        .unwrap();
        assert_eq!(runtime.harness_accounts().is_some(), enabled);
        assert_eq!(root.join(HARNESS_ACCOUNTS_DATABASE).exists(), enabled);
        runtime.shutdown().await.unwrap();
    }
}

fn quota(used: u8) -> ProfileQuotaHealth {
    ProfileQuotaHealth {
        observed_at_ms: 100,
        ordinary_usage_allowed: Some(true),
        spend_control_reached: Some(false),
        windows: vec![QuotaWindow::from_minutes(10080, used, Some(200_100)).unwrap()],
        ..Default::default()
    }
}

#[derive(Clone, Default)]
struct Registry(Arc<std::sync::Mutex<Vec<AccountProfileId>>>);
impl AccountAdapterRegistry for Registry {
    async fn runtime_status(&self, p: &AccountProfile) -> Result<RuntimeStatus, AdapterPortError> {
        self.0.lock().unwrap().push(p.profile_id);
        Ok(RuntimeStatus {
            principal: PrincipalHealth::Authenticated,
            runtime_alive: true,
            cooldown_until_ms: None,
        })
    }
    async fn initial_quota(
        &self,
        _: &AccountProfile,
    ) -> Result<ProfileQuotaHealth, AdapterPortError> {
        Ok(quota(1))
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    clock: Arc<ManualClock>,
    pins: ProviderSessionAccountPinStore,
    registry: Registry,
    scope: ExhaustionScope,
    owner: PersonId,
    store: Arc<tokio::sync::Mutex<ProviderOperationStore>>,
}
impl Fixture {
    async fn new() -> Self {
        let (dir, root) = isolated();
        let store = Arc::new(tokio::sync::Mutex::new(
            ProviderOperationStore::open(&root.join("provider.sqlite"))
                .await
                .unwrap(),
        ));
        let service = String::from(key(1));
        let owner: PersonId = String::from(key(2)).parse().unwrap();
        let scope = ExhaustionScope {
            harness: AccountHarnessKind::Codex,
            machine_id: service.parse().unwrap(),
            owner_person_id: owner.clone(),
        };
        let pins = ProviderSessionAccountPinStore::new(
            store.clone(),
            service.try_into().unwrap(),
            scope.machine_id.clone(),
        );
        Self {
            _dir: dir,
            root,
            clock: clock(),
            pins,
            registry: Registry::default(),
            scope,
            owner,
            store,
        }
    }
    fn request<'a>(&'a self, active_sessions: &'a [SessionRef]) -> PoolRequest<'a> {
        PoolRequest {
            scope: &self.scope,
            requester: &self.owner,
            limit_id: None,
            active_sessions,
        }
    }
    fn default_homes(&self) -> HarnessDefaultHomes {
        HarnessDefaultHomes {
            codex: self.root.join("default"),
            claude: self.root.join(".claude"),
            gemini: self.root.join(".gemini"),
        }
    }
    async fn runtime<H: AccountRouterHookPort>(
        &self,
        hooks: H,
    ) -> HarnessAccountsRuntime<Registry, H> {
        HarnessAccountsRuntime::compose(
            &self.root,
            &self.default_homes(),
            self.clock.clone(),
            self.pins.clone(),
            hooks,
            |_| self.registry.clone(),
        )
        .await
        .unwrap()
    }
    async fn accounts(&self) -> Arc<HarnessAccountsRuntime<Registry, Arc<Events>>> {
        Arc::new(self.runtime(Arc::new(Events::default())).await)
    }
    /// The owner's accounts of the fixture's own harness, as their endpoint holds them.
    fn pool<R: AccountAdapterRegistry + 'static, H: AccountRouterHookPort + 'static>(
        &self,
        runtime: &Arc<HarnessAccountsRuntime<R, H>>,
    ) -> AccountPoolForTest {
        self.pool_of(runtime, &self.owner)
    }
    fn pool_of<R: AccountAdapterRegistry + 'static, H: AccountRouterHookPort + 'static>(
        &self,
        runtime: &Arc<HarnessAccountsRuntime<R, H>>,
        person: &PersonId,
    ) -> AccountPoolForTest {
        AccountPoolForTest::new(runtime, self.scope.harness, person, self.clock.clone())
    }
    /// A session on the endpoint of the fixture's own harness.
    async fn record(&self, name: &str, parent: Option<&str>) -> SessionRef {
        let endpoint = match self.scope.harness {
            AccountHarnessKind::Codex => "codex-local",
            AccountHarnessKind::Claude => "claude-local",
            AccountHarnessKind::Cursor => "cursor-local",
            AccountHarnessKind::Antigravity => "antigravity-local",
            AccountHarnessKind::GrokBuild => "grok-local",
        };
        self.record_on(endpoint, name, parent).await
    }
    async fn record_on(&self, endpoint: &str, name: &str, parent: Option<&str>) -> SessionRef {
        let human = ProviderIdentity::try_human("human".into()).unwrap();
        let target = |id: &str| collaboration_protocol::SessionRef {
            endpoint: collaboration_protocol::EndpointRef {
                service_id: self
                    .scope
                    .machine_id
                    .as_str()
                    .to_owned()
                    .try_into()
                    .unwrap(),
                endpoint_id: endpoint.to_owned().try_into().unwrap(),
            },
            session_id: id.to_owned().try_into().unwrap(),
        };
        self.store
            .lock()
            .await
            .record_session(&ProviderSessionRecord {
                account_profile_id: None,
                desired_state: Default::default(),
                target: target(name),
                // Antigravity records require a provider account. Keep it distinct from
                // the initially empty account_profile_id that selection must fill.
                antigravity_account_id: (endpoint == "antigravity-local")
                    .then(|| key(250).as_uuid()),
                working_directory: "/fixture".to_owned().try_into().unwrap(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                created_by: parent.map_or_else(
                    || human.clone(),
                    |name| ProviderIdentity::Session(target(name)),
                ),
                approver: human,
                updated_at_ms: 100,
                resume: Default::default(),
            })
            .await
            .unwrap();
        SessionRef {
            machine_id: self.scope.machine_id.clone(),
            session_id: name.parse().unwrap(),
        }
    }
    fn profile(&self, id: u8) -> AccountProfile {
        AccountProfile {
            profile_id: key(id),
            label: ProfileLabel::try_from(format!("profile-{id}")).unwrap(),
            harness: self.scope.harness,
            owner_person_id: self.scope.owner_person_id.clone(),
            auth_method: HarnessAuthMethod::OAuth,
            local_principal_digest: None,
            admin_status: ProfileAdminStatus::Enabled,
            credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: 1,
            updated_at_ms: 1,
            principal_slot_id: None,
        }
    }
}
#[derive(Default)]
struct Events(std::sync::Mutex<Vec<AccountRouterHookEvent>>);
impl AccountRouterHookPort for Events {
    async fn emit(&self, event: AccountRouterHookEvent) -> Result<(), AdapterPortError> {
        self.0.lock().unwrap().push(event);
        Ok(())
    }
}

#[tokio::test]
async fn durable_codex_restore_and_load_neutral_warm_turns() {
    let f = Fixture::new().await;
    let hooks = Arc::new(Events::default());
    let runtime = f.runtime(hooks.clone()).await;
    let ctrl = runtime.controller();
    use codex_router_host::WarmAccountPinGate;
    let session = f.record("one", None).await;
    let target = f
        .store
        .lock()
        .await
        .session_target(&session.session_id)
        .await
        .unwrap()
        .unwrap();
    assert!(runtime.acquire_warm_pin(&target).await.unwrap().is_none());
    let req = f.request(std::slice::from_ref(&session));
    let store = ctrl.store();
    store.save_profile(&f.profile(3)).await.unwrap();
    let default_codex = f.default_homes().codex;
    std::fs::create_dir_all(&default_codex).unwrap();
    std::fs::write(default_codex.join("hooks.json"), b"{}").unwrap();
    let (a, spec, guard) = runtime
        .select_and_pin_codex_session(&req, &session, None)
        .await
        .unwrap();
    assert_eq!(a, key(3));
    assert_eq!(spec.mode, LaunchMode::Create);
    assert_eq!(
        std::fs::read(spec.codex_home.join("hooks.json")).unwrap(),
        b"{}"
    );
    assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(a));
    store.save_profile(&f.profile(4)).await.unwrap();
    let b = key(4);
    ctrl.observe_quota(&req, a, quota(30), QuotaUpdateKind::AuthoritativeFull, true)
        .await
        .unwrap();
    let before = ctrl.load_snapshot_for(a).unwrap();
    assert_eq!(before.active_sessions, 1);
    let samples = store
        .load_run_rate_span(a, 10080, 200_100, 100)
        .await
        .unwrap();
    let mut db = <sqlx::SqliteConnection as sqlx::Connection>::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(f.root.join(HARNESS_ACCOUNTS_DATABASE))
            .read_only(true),
    )
    .await
    .unwrap();
    let count = "SELECT count(*) FROM quota_run_rate_observations WHERE profile_id=?";
    assert_eq!(
        sqlx::query_scalar::<_, i64>(count)
            .bind(String::from(a))
            .fetch_one(&mut db)
            .await
            .unwrap(),
        1
    );
    let span = samples.expect("quota sample");
    assert_eq!(span.first, span.last);
    assert_eq!(span.first.observed_at_ms, 100);
    f.registry.0.lock().unwrap().clear();
    for _ in 0..6 {
        let _warm = runtime.acquire_warm_pin(&target).await.unwrap().unwrap();
        assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(a));
        assert_eq!(ctrl.load_snapshot_for(a).unwrap(), before);
        assert_eq!(
            ctrl.load_snapshot_for(b).unwrap(),
            ProfileLoadSnapshot::default()
        );
    }
    assert_eq!(*f.registry.0.lock().unwrap(), vec![a; 6]);
    assert_eq!(
        store
            .load_run_rate_span(a, 10080, 200_100, 100)
            .await
            .unwrap(),
        samples
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(count)
            .bind(String::from(a))
            .fetch_one(&mut db)
            .await
            .unwrap(),
        1
    );
    drop(db);
    for status in [
        ProfileAdminStatus::Draining,
        ProfileAdminStatus::Disabled,
        ProfileAdminStatus::Retired,
    ] {
        ctrl.set_admin_status(a, status).await.unwrap();
        assert!(runtime.acquire_warm_pin(&target).await.is_err());
        assert!(
            runtime
                .acquire_cache_warm_pin(&req, &session)
                .await
                .is_err()
        );
    }
    ctrl.set_admin_status(a, ProfileAdminStatus::Enabled)
        .await
        .unwrap();
    ctrl.observe_quota(
        &req,
        a,
        quota(100),
        QuotaUpdateKind::AuthoritativeFull,
        false,
    )
    .await
    .unwrap();
    assert!(
        runtime
            .acquire_cache_warm_pin(&req, &session)
            .await
            .is_err()
    );
    assert_eq!(
        ctrl.load_snapshot_for(b).unwrap(),
        ProfileLoadSnapshot::default()
    );
    assert!(hooks.0.lock().unwrap().is_empty());
    runtime
        .on_codex_door_crashed(a, spec.door_epoch)
        .await
        .unwrap();
    drop(guard);
    assert!(
        runtime
            .validate_prompt_dispatch(&session, a, spec.door_epoch)
            .await
            .is_err()
    );
    f.clock.advance(Duration::from_secs(2)).unwrap();
    let updated_hooks = br#"{"hooks":{}}"#;
    std::fs::write(default_codex.join("hooks.json"), updated_hooks).unwrap();
    let (restored, next, _guard) = runtime
        .restore_pinned_codex_session(&req, &session)
        .await
        .unwrap();
    assert_eq!(restored, a);
    assert_eq!(
        next.mode,
        LaunchMode::RestorePinned {
            session: session.clone()
        }
    );
    assert_eq!(next.codex_home, spec.codex_home);
    assert_eq!(
        std::fs::read(next.codex_home.join("hooks.json")).unwrap(),
        updated_hooks
    );
    assert_ne!(next.door_epoch, spec.door_epoch);
    runtime
        .validate_prompt_dispatch(&session, a, next.door_epoch)
        .await
        .unwrap();
    assert!(
        runtime
            .validate_prompt_dispatch(&session, b, next.door_epoch)
            .await
            .is_err()
    );
    assert_eq!(ctrl.prune_run_rate_observations(2000, 1).await.unwrap(), 0);
    assert_eq!(ctrl.prune_run_rate_observations(1999, 1).await.unwrap(), 1);
    assert!(ctrl.prune_run_rate_observations(-1, 1).await.is_err());
}

#[tokio::test]
async fn one_codex_account_reports_a_refused_login_in_the_turn_error() {
    let f = Fixture::new().await;
    let hooks = Arc::new(Events::default());
    let runtime = f.runtime(hooks.clone()).await;
    let session = f.record("one", None).await;
    let req = f.request(std::slice::from_ref(&session));
    let profile = f.profile(3);
    runtime
        .controller()
        .store()
        .save_profile(&profile)
        .await
        .unwrap();
    let (id, spec, _guard) = runtime
        .select_and_pin_codex_session(&req, &session, None)
        .await
        .unwrap();
    for code in ["serverOverloaded", "unauthorized"] {
        let sign_ins = runtime.controller().sign_in_count(id);
        let mut error: codex_account_adapter::wire::TurnError =
            serde_json::from_value(serde_json::json!({"message":"fixture","codexErrorInfo":code}))
                .unwrap();
        runtime
            .observe_codex_turn_error(&session, id, spec.door_epoch, sign_ins, &mut error)
            .await
            .unwrap();
        if code == "serverOverloaded" {
            assert_eq!(error.message, "fixture");
            assert!(hooks.0.lock().unwrap().is_empty());
        } else {
            let answer = error.message;
            assert!(answer.contains(profile.label.as_str()) && answer.contains("sign in again"));
            assert!(
                !answer.contains("quota")
                    && !answer.contains("unavailable")
                    && !answer.contains(&String::from(id))
            );
            assert!(matches!(
                hooks.0.lock().unwrap().as_slice(),
                [AccountRouterHookEvent::AccountNeedsSignIn { .. }]
            ));
        }
    }
}
