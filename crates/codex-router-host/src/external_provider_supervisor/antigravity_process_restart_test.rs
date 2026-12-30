//! Kill the actual managed supervisor process at durable boundaries. A second
//! supervisor opens the same files and routes through the real ACP child.
use super::{admitted_profile, with_profile_host};
use crate::{
    ExternalProviderLaunchBinding, ExternalProviderSupervisor,
    external_provider_supervisor::AdmissionTestPause,
};
use codex_router_antigravity_pool::AntigravityAccountPool;
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationBindingIdentity, ConversationCreateRequest, ConversationLoadRequest,
    ConversationOperationReconcileRequest, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, ConversationPromptRequest,
    MessageContent, MessageDelivery, MessageText, OperationId, ProviderBindingIdentity,
    ProviderOperationEffect, ProviderOperationStage, ProviderReconciliationState,
    ProviderRequestedPolicy, ProviderRequestedSettings, RouterAccess, SessionRef,
};
use router_clock::ManualClock;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, sync::Arc};
use switchboard_session_store::ProviderOperationStore;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{Mutex, oneshot},
};
use uuid::Uuid;

#[path = "antigravity_damaged_pin_test.rs"]
mod damaged_pin;
use damaged_pin::{DAMAGED_SESSION, seed_damaged_pin};

#[path = "antigravity_reservation_test.rs"]
mod reservation_tests;

fn prepare_root() -> tempfile::TempDir {
    // Leave room for fixture-profile/before.sock under Darwin’s Unix socket limit.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let root = tempfile::tempdir_in(workspace).unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    node_test_fixture::write_node_fixture(
        &root.path().join("agy"),
        acp_provider_adapters::ANTIGRAVITY_FIXTURE,
        &serde_json::Value::Null,
    )
    .unwrap();
    root
}

fn write_profile(home: &Path, principal: &str, prefix: &str, quota: &str) {
    codex_router_antigravity_pool::profile_lock::private_directory(home).unwrap();
    for (file, value) in [
        ("principal", principal),
        ("prefix", prefix),
        ("quota", quota),
    ] {
        fs::write(home.join(file), value).unwrap();
    }
}

struct SupervisorRig {
    supervisor: ExternalProviderSupervisor,
    binding: ProviderBindingIdentity,
    pool: Arc<AntigravityAccountPool>,
}

impl SupervisorRig {
    async fn open(root: &Path, binding: ProviderBindingIdentity) -> Self {
        let mut config =
            ExternalProviderLaunchBinding::antigravity(root.join("agy"), vec!["acp".into()])
                .unwrap();
        config.antigravity_root = Some(root.into());
        let store = Arc::new(Mutex::new(
            ProviderOperationStore::open(&root.join("provider.sqlite"))
                .await
                .unwrap(),
        ));
        let clock = Arc::new(ManualClock::new("2026-12-12T00:00:00Z".parse().unwrap()));
        let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
            clock.clone(),
            crate::provider_test_support::registration_scope(store.clone()),
        ));
        let endpoint = message_board::SessionEndpointRef {
            service_id: message_board::ServiceId::try_from(String::from(
                binding.endpoint.service_id.clone(),
            ))
            .unwrap(),
            endpoint_id: message_board::EndpointId::try_from("antigravity-local".to_owned())
                .unwrap(),
        };
        let profiles = crate::provider_startup_composition::start_fixture_profiles(
            &config,
            &store,
            &binding.endpoint,
            Vec::new(),
            hub,
            endpoint,
            clock.clone(),
        )
        .await
        .unwrap();
        let pool = profiles.first().unwrap().1.pool.clone();
        let bindings = profiles
            .into_iter()
            .map(|(runtime, profile)| {
                let mut entry = runtime.into_binding(binding.clone());
                entry.profile = Some(profile);
                entry
            })
            .collect();
        let supervisor = ExternalProviderSupervisor::new(bindings, store, clock).unwrap();
        Self {
            supervisor,
            binding,
            pool,
        }
    }

    fn request(&self, id: OperationId, root: &Path) -> ConversationCreateRequest {
        let caller = crate::external_provider_supervisor::tests::requester();
        ConversationCreateRequest {
            session_kind: None,
            operation_id: id,
            endpoint: self.binding.endpoint.clone(),
            generation: None,
            working_directory: root.display().to_string().try_into().unwrap(),
            created_by: caller.clone().into(),
            approver: caller.into(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            settings: Some(ProviderRequestedSettings {
                mode: Some("auto".into()),
                ..Default::default()
            }),
            work_roots: Vec::new(),
            target_machine_id: None,
            full_access_approval_id: None,
        }
    }
    async fn load_then_prompt(&self, target: SessionRef, root: &Path) {
        let caller = crate::external_provider_supervisor::tests::requester();
        let load = OperationId::generate();
        self.supervisor
            .load(ConversationLoadRequest {
                operation_id: load.clone(),
                target: target.clone(),
                generation: None,
                working_directory: root.display().to_string().try_into().unwrap(),
                requested_by: caller.clone().into(),
                approver: caller.clone().into(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
            })
            .await
            .unwrap();
        assert!(matches!(
            self.supervisor.wait(wait(load)).await.unwrap().output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Loaded { .. }
            }
        ));
        let prompt = OperationId::generate();
        self.supervisor
            .prompt(ConversationPromptRequest {
                operation_id: prompt.clone(),
                target: target.clone(),
                generation: None,
                requested_by: caller.clone().into(),
                approver: caller.clone().into(),
                prompt: MessageContent::Agent {
                    sender: caller,
                    text: MessageText::try_from("probe".to_owned()).unwrap(),
                },
                delivery: MessageDelivery::Queue,
                input_id: None,
            })
            .await
            .unwrap();
        let ConversationOperationWaitOutput::Available {
            settlement:
                ConversationOperationSettlement::PromptCompleted {
                    target: returned,
                    response: Some(response),
                    ..
                },
        } = self.supervisor.wait(wait(prompt)).await.unwrap().output
        else {
            panic!("pinned prompt must complete")
        };
        assert_eq!(returned, target);
        assert_eq!(String::from(response), "fixture");
    }
}

fn wait(operation_id: OperationId) -> ConversationOperationWaitRequest {
    ConversationOperationWaitRequest {
        operation_id,
        timeout_seconds: 5.try_into().unwrap(),
    }
}

fn pause() -> (
    AdmissionTestPause,
    oneshot::Receiver<()>,
    oneshot::Sender<()>,
) {
    let (entered, reached) = oneshot::channel();
    let (resume, release) = oneshot::channel();
    (AdmissionTestPause { entered, release }, reached, resume)
}

const ROOT: &str = "ROUTER_AGY_RESTART_FIXTURE";
const ID: &str = "ROUTER_AGY_RESTART_OPERATION";
const STAGE: &str = "ROUTER_AGY_STOP_STAGE";

async fn stop_point(root: &Path, stage: &str) {
    let mut socket = UnixStream::connect(root.join("ready.sock")).await.unwrap();
    socket.write_all(stage.as_bytes()).await.unwrap();
    std::future::pending::<()>().await;
}

#[tokio::test]
async fn managed_child() {
    let Some(path) = std::env::var_os(ROOT) else {
        return;
    };
    let root = Path::new(&path);
    let stage = std::env::var(STAGE).unwrap();
    let id = OperationId::try_from(std::env::var(ID).unwrap()).unwrap();
    let launch = ExternalProviderLaunchBinding::antigravity(root.join("agy"), vec!["acp".into()])
        .unwrap()
        .launch;
    with_profile_host(root, launch, async |host| {
        let supervisor = &host.supervisor;
        let admitted = admitted_profile(host, root, id.clone(), "auto");
        let pool = supervisor
            .antigravity_pool_for_test(&host.binding.endpoint)
            .unwrap();
        match stage.as_str() {
            "admitted" => {
                let (hold, reached, _release) = pause();
                *supervisor
                    .controller
                    .test_state()
                    .dispatch_mark_test_pause
                    .lock()
                    .unwrap() = Some(hold);
                supervisor.create_admitted(admitted).await.unwrap();
                reached.await.unwrap();
                assert_eq!(pool.active_reservations(), 1);
                stop_point(root, &stage).await;
            }
            "launched" => {
                let (reached, _release) =
                    supervisor.hold_before_initial_register_for_test().unwrap();
                supervisor.create_admitted(admitted).await.unwrap();
                reached.await.unwrap();
                assert_eq!(pool.active_reservations(), 1);
                stop_point(root, &stage).await;
            }
            "dispatched" | "registered" | "target" => {
                let before = stage == "dispatched";
                let path = root.join("fixture-profile").join(if before {
                    "before.sock"
                } else {
                    "after.sock"
                });
                let listener = UnixListener::bind(&path).unwrap();
                supervisor.create_admitted(admitted).await.unwrap();
                let (mut socket, _) = listener.accept().await.unwrap();
                assert_eq!(socket.read_u8().await.unwrap(), b'R');
                fs::remove_file(path).unwrap();
                if stage == "target" {
                    let mut next = host
                        .store
                        .lock()
                        .await
                        .pause_next_admission_after_commit_for_test();
                    socket.write_all(b"go").await.unwrap();
                    socket.shutdown().await.unwrap();
                    next.reached().await;
                    assert_eq!(pool.active_reservations(), 1);
                    stop_point(root, &stage).await;
                }
                assert_eq!(pool.active_reservations(), 1);
                stop_point(root, &stage).await;
            }
            "settled" => {
                supervisor.create_admitted(admitted).await.unwrap();
                assert!(matches!(
                    supervisor.wait(wait(id.clone())).await.unwrap().output,
                    ConversationOperationWaitOutput::Available {
                        settlement: ConversationOperationSettlement::Created { .. }
                    }
                ));
                assert_eq!(pool.active_reservations(), 0);
                stop_point(root, &stage).await;
            }
            _ => panic!("unexpected stop stage"),
        }
    })
    .await;
}

async fn stop_managed_host(stage: &str) {
    let root = prepare_root();
    let path = root.path();
    let profile = path.join("fixture-profile");
    write_profile(&profile, "fixture", "1", "0.9");
    let id = OperationId::generate();
    let ready = UnixListener::bind(path.join("ready.sock")).unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("{module}::managed_child"),
            "--nocapture",
        ])
        .env("TMPDIR", path)
        .env(ROOT, path)
        .env(ID, id.as_str())
        .env(STAGE, stage)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (mut witness, _) = tokio::select! {
        connection=ready.accept()=>connection.unwrap(),
        ended=child.wait()=>panic!("child did not reach {stage}: {ended:?}"),
    };
    let mut checkpoint = vec![0; stage.len()];
    witness.read_exact(&mut checkpoint).await.unwrap();
    assert_eq!(checkpoint, stage.as_bytes());
    child.kill().await.unwrap();
    assert!(!child.wait().await.unwrap().success());

    let mut store = ProviderOperationStore::open(&path.join("provider.sqlite"))
        .await
        .unwrap();
    let record = store.inspect(&id).await.unwrap().unwrap();
    let ConversationBindingIdentity::ExternalProvider { binding } = record.binding.clone() else {
        panic!("native binding")
    };
    let pin = record.antigravity_account_id.unwrap();
    assert_eq!(pin, Uuid::from_u128(0x00000000000070008000000000000001));
    let registered = matches!(stage, "registered" | "target" | "settled");
    assert_eq!(
        record.target.is_some(),
        matches!(stage, "target" | "settled"),
        "{stage}"
    );
    assert_eq!(
        record.stage,
        match stage {
            "admitted" => ProviderOperationStage::Admitted,
            "settled" => ProviderOperationStage::Terminal,
            _ => ProviderOperationStage::MayHaveDispatched,
        }
    );
    let target = SessionRef {
        endpoint: binding.endpoint.clone(),
        session_id: "019f0000-0000-7000-8000-100000000001"
            .to_owned()
            .try_into()
            .unwrap(),
    };
    let registration = store.provider_registration_state(&target).await.unwrap();
    use switchboard_session_store_contracts::ProviderRegistrationState;
    match stage {
        "admitted" | "dispatched" => assert!(registration.is_none()),
        "launched" => assert!(matches!(
            registration,
            Some(ProviderRegistrationState::Launched { .. })
        )),
        _ => assert!(matches!(
            registration,
            Some(ProviderRegistrationState::Registered { .. })
        )),
    }
    assert_eq!(
        store
            .session_record(&target)
            .await
            .unwrap()
            .map(|r| r.antigravity_account_id),
        registered.then_some(Some(pin))
    );
    if stage == "settled" {
        seed_damaged_pin(path, &mut store, &target).await;
    }
    let rig = SupervisorRig::open(path, binding).await;
    if stage == "settled" {
        assert!(matches!(
            rig.pool.pin(DAMAGED_SESSION),
            Err(codex_router_antigravity_pool::PoolError::Unavailable)
        ));
    }
    assert_eq!(rig.pool.active_reservations(), 0);
    let replay = rig
        .supervisor
        .create(rig.request(id.clone(), path))
        .await
        .unwrap();
    assert_eq!(replay.operation.operation_id, id);
    assert_eq!(rig.pool.active_reservations(), 0);
    let reconciled = rig
        .supervisor
        .reconcile(ConversationOperationReconcileRequest {
            operation_id: id.clone(),
        })
        .await
        .unwrap();
    let expected = match stage {
        "admitted" => (
            ProviderOperationEffect::None,
            ProviderReconciliationState::Confirmed,
        ),
        "settled" => (
            ProviderOperationEffect::Applied,
            ProviderReconciliationState::Confirmed,
        ),
        "target" => (
            ProviderOperationEffect::Unknown,
            ProviderReconciliationState::Unresolved,
        ),
        _ => (
            ProviderOperationEffect::Unknown,
            ProviderReconciliationState::NotReconcilable,
        ),
    };
    assert_eq!(
        (reconciled.effect, reconciled.reconciliation),
        expected,
        "{stage}"
    );
    if registered {
        assert_eq!(
            rig.pool
                .pin(&String::from(target.session_id.clone()))
                .unwrap(),
            pin
        );
        rig.load_then_prompt(target, path).await;
    }
    let calls = || {
        fs::read_to_string(profile.join("calls"))
            .unwrap()
            .lines()
            .filter(|line| *line == "session/new")
            .count()
    };
    assert_eq!(
        calls(),
        usize::from(stage != "admitted"),
        "replayed create at {stage}"
    );
    if stage == "dispatched" {
        let new_id = OperationId::generate();
        rig.supervisor
            .create(rig.request(new_id.clone(), path))
            .await
            .unwrap();
        rig.supervisor.wait(wait(new_id)).await.unwrap();
        assert_eq!(calls(), 2, "fresh operation can use the released profile");
    }
    assert_eq!(rig.pool.active_reservations(), 0);
    rig.supervisor.shutdown().await.unwrap();
    store.close().await.unwrap();
}

#[path = "antigravity/antigravity_cache_pruning_test.rs"]
mod antigravity_cache_pruning_test;

#[test]
fn stopped_host_reopens_each_commit_boundary_without_replaying_create() {
    use central_engine_test_support::reach::ReachTracker;
    const STAGES: [&str; 6] = [
        "admitted",
        "dispatched",
        "launched",
        "registered",
        "target",
        "settled",
    ];
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut reach = ReachTracker::new(&STAGES);
    eprintln!("managed process restart seed=0xa677");
    hegel::Hegel::new(|case| {
        let stage =
            STAGES[usize::from(case.draw(hegel::generators::integers::<u8>().max_value(5)))];
        runtime.block_on(stop_managed_host(stage));
        reach.mark(stage);
    })
    .settings(
        hegel::Settings::new()
            .seed(Some(0xa677))
            .suppress_health_check([hegel::HealthCheck::TooSlow]),
    )
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}
