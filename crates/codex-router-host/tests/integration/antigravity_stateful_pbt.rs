//! Real Host and SQLite. Only the remote AGY program is controlled.
use crate::provider_conversation_submission::{
    submit_provider_create, submit_provider_load, submit_provider_prompt,
};
use central_engine_test_support::reach::ReachTracker;
use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderStartup,
};
use codex_router_state::{
    antigravity_accounts::{
        AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome, EnrolledPrincipal,
        ReauthResult, new_identity,
    },
    provider_proxy_database_path,
    sqlite::AsyncSqliteStateStore,
};
use collaboration_client::CollaborationClient;
use collaboration_protocol::{
    ConversationCreateRequest, ConversationLoadRequest, ConversationPromptRequest, EndpointRef,
    MessageContent, MessageText, OperationId, ProviderOperationEffect, ProviderReconciliationState,
    ProviderRequestedPolicy, ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess,
    SessionRef,
};
use hegel::generators as gs;
use router_clock::{ManualClock, RuntimeClock};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
};
use uuid::Uuid;

#[path = "antigravity_concurrent_histories.rs"]
mod concurrent_histories;
#[path = "antigravity_crash_stages.rs"]
mod crash_stages;
#[path = "antigravity_launch_cases.rs"]
mod launch_cases;
#[path = "antigravity_older_sessions.rs"]
mod older_sessions;
#[path = "antigravity_pool_histories.rs"]
mod pool_histories;
#[path = "antigravity_runtime_retirement.rs"]
mod runtime_retirement;

struct Rig {
    directory: tempfile::TempDir,
    accounts: [Uuid; 2],
    clock: Arc<ManualClock>,
}
struct Running {
    host: CollaborationRuntime,
    client: CollaborationClient,
    endpoint: EndpointRef,
    actor: SessionRef,
    cwd: ProviderWorkingDirectory,
}

impl Rig {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let clock = Arc::new(ManualClock::new("2026-12-11T00:00:00Z".parse().unwrap()));
        let store = AsyncSqliteStateStore::open(&provider_proxy_database_path(path))
            .await
            .unwrap();
        let mut ids = Vec::new();
        for (name, prefix, quota) in [("first", "1", "0.9"), ("second", "2", "0.8")] {
            let profile = path.join(name);
            fs::create_dir(&profile).unwrap();
            fs::write(profile.join("principal"), name).unwrap();
            fs::write(profile.join("quota"), quota).unwrap();
            fs::write(profile.join("prefix"), prefix).unwrap();
            let id = AntigravityAccountId::new(clock.utc_now()).unwrap();
            store
                .register_antigravity_account(
                    id,
                    &AntigravityAccountLabel::parse(name).unwrap(),
                    &AntigravityProfileHome::parse(&profile).unwrap(),
                    &EnrolledPrincipal::from_status(name).unwrap(),
                    clock.utc_now(),
                )
                .await
                .unwrap();
            ids.push(id.uuid());
        }
        store.close().await.unwrap();
        node_test_fixture::write_node_fixture(
            &path.join("agy"),
            acp_provider_adapters::ANTIGRAVITY_FIXTURE,
            &serde_json::Value::Null,
        )
        .unwrap();
        Self {
            directory: root,
            accounts: ids.try_into().unwrap(),
            clock,
        }
    }
    fn bind_selection_doors(
        &self,
        pool: &Arc<codex_router_antigravity_pool::AntigravityAccountPool>,
    ) -> codex_router_antigravity_pool::AccountSlotTable<(), ()> {
        let doors = codex_router_antigravity_pool::AccountSlotTable::new(
            pool.clone(),
            (),
            |(), ()| {},
            |_| async {},
        );
        for account in self.accounts {
            doors
                .install_boot(
                    account,
                    pool.account(account).unwrap().fence.revision,
                    Arc::new(()),
                )
                .unwrap();
        }
        doors
    }

    fn path(&self) -> &Path {
        self.directory.path()
    }
    fn profile(&self, index: usize) -> PathBuf {
        self.path().join(["first", "second"][index])
    }
    async fn store(&self) -> ProviderOperationStore {
        ProviderOperationStore::open(&self.path().join("provider-operations.sqlite"))
            .await
            .unwrap()
    }
    fn launch(&self) -> ExternalProviderStartup {
        let path = self.path();
        let mut binding =
            ExternalProviderLaunchBinding::antigravity(path.join("agy"), vec!["acp".into()])
                .unwrap();
        binding.antigravity_root = Some(path.to_owned());
        ExternalProviderStartup::Launch(binding)
    }
    fn inputs(&self) -> CollaborationRuntimeInputs {
        let path = self.path();
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: path.to_owned(),
            codex_home: path.to_owned(),
            backend_socket: path.join("unused.sock"),
            mcp_bind: ([127, 0, 0, 1], 0).into(),
            native_schema: None,
            peer_registry_directory: None,
            remote_control_server_name: None,
            owner_human_id: None,
        }
    }
    async fn start(&self) -> Running {
        let host = Box::pin(
            CollaborationRuntime::runtime_test_start_with_provider_clock(
                self.inputs(),
                vec![self.launch()],
                self.clock.clone(),
            ),
        )
        .await
        .unwrap();
        self.connect(host).await
    }
    async fn connect(&self, host: CollaborationRuntime) -> Running {
        let path = self.path();
        let client = CollaborationClient::connect(path, "profile-test", "1")
            .await
            .unwrap();
        let mut endpoints = client
            .list_endpoints()
            .await
            .unwrap()
            .endpoints
            .into_iter()
            .filter(|e| String::from(e.endpoint.endpoint_id.clone()) == "antigravity-local");
        let public = endpoints.next().unwrap();
        assert!(!public.channels.is_empty(), "{:?}", public.availability);
        assert!(endpoints.next().is_none());
        let endpoint = public.endpoint;
        let actor = SessionRef {
            endpoint: EndpointRef {
                service_id: endpoint.service_id.clone(),
                endpoint_id: "codex-local".to_owned().try_into().unwrap(),
            },
            session_id: "operator".to_owned().try_into().unwrap(),
        };
        Running {
            host,
            client,
            endpoint,
            actor,
            cwd: path.display().to_string().try_into().unwrap(),
        }
    }
    async fn pinned(&self, operation: &OperationId, expected: usize) -> SessionRef {
        let mut store = self.store().await;
        let row = store.inspect(operation).await.unwrap().unwrap();
        assert_eq!(row.antigravity_account_id, Some(self.accounts[expected]));
        let target = row.target.unwrap();
        let session = store.session_record(&target).await.unwrap().unwrap();
        assert_eq!(session.antigravity_account_id, row.antigravity_account_id);
        assert_eq!(
            String::from(target.session_id.clone())
                .split('-')
                .next_back()
                .unwrap()
                .chars()
                .next()
                .unwrap()
                .to_digit(10),
            Some(u32::try_from(expected + 1).unwrap())
        );
        target
    }
}

impl Running {
    fn create(&self, operation_id: OperationId) -> ConversationCreateRequest {
        ConversationCreateRequest {
            session_kind: None,
            operation_id,
            endpoint: self.endpoint.clone(),
            generation: None,
            working_directory: self.cwd.clone(),
            created_by: self.actor.clone().into(),
            approver: self.actor.clone().into(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            settings: Some(ProviderRequestedSettings {
                mode: Some("auto".into()),
                ..Default::default()
            }),
            work_roots: vec![],
            target_machine_id: None,
            full_access_approval_id: None,
        }
    }
    fn prompt(&self, target: &SessionRef) -> ConversationPromptRequest {
        ConversationPromptRequest {
            operation_id: OperationId::generate(),
            target: target.clone(),
            generation: None,
            requested_by: self.actor.clone().into(),
            approver: self.actor.clone().into(),
            prompt: MessageContent::Agent {
                sender: self.actor.clone(),
                text: MessageText::try_from("fixture".to_owned()).unwrap(),
            },
            delivery: collaboration_protocol::MessageDelivery::Queue,
            input_id: None,
        }
    }
    async fn load(&self, target: &SessionRef) {
        submit_provider_load(
            &self.client,
            ConversationLoadRequest {
                operation_id: OperationId::generate(),
                target: target.clone(),
                generation: None,
                working_directory: self.cwd.clone(),
                requested_by: self.actor.clone().into(),
                approver: self.actor.clone().into(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
            },
        )
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn admission_precedes_native_id_and_restart_keeps_both_pins() {
    let rig = Rig::new().await;
    let running = rig.start().await;
    let a = OperationId::generate();
    let b = OperationId::generate();
    let socket = rig.profile(0).join("before.sock");
    let barrier = UnixListener::bind(&socket).unwrap();
    let first = submit_provider_create(&running.client, running.create(a.clone()));
    let second = async {
        let (mut connection, _) = barrier.accept().await.unwrap();
        assert_eq!(connection.read_u8().await.unwrap(), b'R');
        let admitted = rig.store().await.inspect(&a).await.unwrap().unwrap();
        assert_eq!(admitted.antigravity_account_id, Some(rig.accounts[0]));
        assert!(admitted.target.is_none());
        submit_provider_create(&running.client, running.create(b.clone()))
            .await
            .unwrap();
        connection.write_all(b"continue").await.unwrap();
    };
    let (result, ()) = tokio::join!(first, second);
    result.unwrap();
    let targets = [rig.pinned(&a, 0).await, rig.pinned(&b, 1).await];
    running.host.shutdown().await.unwrap();
    fs::write(rig.profile(0).join("quota"), "0").unwrap();
    let restored = rig.start().await;
    for (index, target) in targets.iter().enumerate() {
        restored.load(target).await;
        submit_provider_prompt(&restored.client, restored.prompt(target))
            .await
            .unwrap();
        let calls = fs::read_to_string(rig.profile(index).join("calls")).unwrap();
        assert_eq!(
            calls.lines().filter(|line| *line == "session/new").count(),
            1
        );
        assert!(calls.contains("session/load") && calls.contains("session/prompt"));
    }
    restored.host.shutdown().await.unwrap();
}

#[tokio::test]
async fn quota_failure_is_confirmed_before_a_later_quote_and_corruption_stays_unknown() {
    let rig = Rig::new().await;
    let runtime = rig.start().await;
    let id = OperationId::generate();
    submit_provider_create(&runtime.client, runtime.create(id.clone()))
        .await
        .unwrap();
    let target = rig.pinned(&id, 0).await;
    for action in ["quota", "quote", "coded", "corrupt"] {
        fs::write(rig.profile(0).join("action"), action).unwrap();
        let request = runtime.prompt(&target);
        let op = request.operation_id.clone();
        let result = submit_provider_prompt(&runtime.client, request).await;
        let row = rig.store().await.inspect(&op).await.unwrap().unwrap();
        match action {
            "quote" => {
                result.unwrap();
                assert_eq!(row.effect, ProviderOperationEffect::Applied);
            }
            "corrupt" => {
                assert!(result.is_err());
                assert_eq!(row.effect, ProviderOperationEffect::Unknown);
            }
            _ => {
                let message = format!("{:?}", result.expect_err("quota refusal"));
                assert!(
                    message.contains("RESOURCE_EXHAUSTED") && message.contains("first"),
                    "{message}"
                );
                assert_eq!(row.effect, ProviderOperationEffect::None);
                assert_eq!(
                    row.reconciliation_state,
                    ProviderReconciliationState::Confirmed
                );
            }
        }
    }
    runtime.host.shutdown().await.unwrap();
}

#[test]
fn native_cli_quota_refresh_and_stale_finisher_refusal() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    eprintln!("native CLI seed=0xa672");
    let mut reach =
        ReachTracker::new(&["unequal", "stale", "mismatch", "snapshot refresh", "switch"]);
    hegel::Hegel::new(|case| {
        let next = case.draw(gs::integers::<u8>().min_value(1).max_value(8));
        let mismatch = case.draw(gs::booleans());
        runtime.block_on(async {
            use acp_provider_adapters::antigravity_profile_adapter::NativeAntigravityCli;
            use codex_router_antigravity_pool::{AntigravityAccountPool, ModelFamily};
            let rig = Rig::new().await;
            let pool = AntigravityAccountPool::open(
                rig.path().to_owned(),
                rig.clock.clone(),
                Arc::new(NativeAntigravityCli {
                    executable: rig.path().join("agy"),
                }),
            )
            .await
            .unwrap();
            let _doors = rig.bind_selection_doors(&pool);
            let reserve = || pool.select_and_reserve(ModelFamily::Gemini);
            let first = reserve().await.unwrap();
            let second = reserve().await.unwrap();
            assert_eq!([first.id(), second.id()], rig.accounts);
            assert!(matches!(
                reserve().await,
                Err(codex_router_antigravity_pool::PoolError::Busy)
            ));
            reach.mark("unequal");
            drop((first, second));
            fs::write(rig.profile(0).join("quota"), "0").unwrap();
            rig.clock
                .advance(Duration::from_secs(301 + u64::from(next)))
                .unwrap();
            assert_eq!(reserve().await.unwrap().id(), rig.accounts[1]);
            reach.mark("switch");
            let state = AsyncSqliteStateStore::open(&provider_proxy_database_path(rig.path()))
                .await
                .unwrap();
            let id = AntigravityAccountId::try_from(rig.accounts[1]).unwrap();
            let now = rig.clock.utc_now();
            let old = new_identity(now).unwrap();
            let current = new_identity(now).unwrap();
            state.begin_reauth(id, old, false, now).await.unwrap();
            state.begin_reauth(id, current, true, now).await.unwrap();
            assert!(
                state
                    .finish_reauth(id, old, ReauthResult::Valid, now)
                    .await
                    .is_err()
            );
            reach.mark("stale");
            state
                .finish_reauth(
                    id,
                    current,
                    if mismatch {
                        ReauthResult::PrincipalMismatch
                    } else {
                        ReauthResult::Valid
                    },
                    now,
                )
                .await
                .unwrap();
            assert_eq!(pool.dispatch_lease(id.uuid()).await.is_err(), mismatch);
            if mismatch {
                reach.mark("mismatch");
            }
            fs::write(rig.profile(0).join("quota"), "1").unwrap();
            rig.clock.advance(Duration::from_secs(301)).unwrap();
            assert_eq!(reserve().await.unwrap().id(), rig.accounts[0]);
            reach.mark("snapshot refresh");
        });
    })
    .settings(hegel::Settings::new().test_cases(16).seed(Some(0xa672)))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}

#[tokio::test]
async fn held_quota_rejection_releases_the_real_queued_input() {
    let rig = Rig::new().await;
    let running = rig.start().await;
    let create = OperationId::generate();
    submit_provider_create(&running.client, running.create(create.clone()))
        .await
        .unwrap();
    let target = rig.pinned(&create, 0).await;
    let home = rig.profile(0);
    fs::write(home.join("action"), "quota").unwrap();
    let barrier = UnixListener::bind(home.join("prompt.sock")).unwrap();
    let first = crate::provider_conversation_submission::spawn_provider_prompt(
        &running.client,
        running.prompt(&target),
    );
    let (mut connection, _) = barrier.accept().await.unwrap();
    assert_eq!(connection.read_u8().await.unwrap(), b'R');
    let file = codex_router_antigravity_pool::profile_lock::lock_file(rig.path(), rig.accounts[0])
        .unwrap();
    assert!(matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock)));
    let queued = running.prompt(&target);
    let second_id = queued.operation_id.clone();
    let second =
        crate::provider_conversation_submission::spawn_provider_prompt(&running.client, queued);
    let mut store = rig.store().await;
    while store.inspect(&second_id).await.unwrap().is_none() {
        assert!(
            !second.is_finished(),
            "queued prompt ended before admission"
        );
        tokio::task::yield_now().await;
    }
    assert_eq!(
        fs::read_to_string(home.join("calls"))
            .unwrap()
            .lines()
            .filter(|line| *line == "session/prompt")
            .count(),
        1
    );
    fs::write(home.join("action"), "quote").unwrap();
    fs::remove_file(home.join("prompt.sock")).unwrap();
    connection.write_all(b"release").await.unwrap();
    connection.shutdown().await.unwrap();
    let rejected = first.await.unwrap().expect_err("quota refusal");
    assert!(format!("{rejected:?}").contains("RESOURCE_EXHAUSTED"));
    second.await.unwrap().unwrap();
    assert_eq!(
        store.inspect(&second_id).await.unwrap().unwrap().effect,
        ProviderOperationEffect::Applied
    );
    running.host.shutdown().await.unwrap();
}

#[tokio::test]
async fn held_after_native_id_still_occupies_the_first_profile() {
    let rig = Rig::new().await;
    let running = rig.start().await;
    let a = OperationId::generate();
    let b = OperationId::generate();
    let socket = rig.profile(0).join("after.sock");
    let barrier = UnixListener::bind(&socket).unwrap();
    let first = submit_provider_create(&running.client, running.create(a.clone()));
    let second = async {
        let (mut connection, _) = barrier.accept().await.unwrap();
        assert_eq!(connection.read_u8().await.unwrap(), b'R');
        assert!(
            fs::read_to_string(rig.profile(0).join("calls"))
                .unwrap()
                .contains("session/set_mode")
        );
        submit_provider_create(&running.client, running.create(b.clone()))
            .await
            .unwrap();
        rig.pinned(&b, 1).await;
        fs::remove_file(socket).unwrap();
        connection.write_all(b"release").await.unwrap();
        connection.shutdown().await.unwrap();
    };
    let (result, ()) = tokio::join!(first, second);
    result.unwrap();
    rig.pinned(&a, 0).await;
    running.host.shutdown().await.unwrap();
}
