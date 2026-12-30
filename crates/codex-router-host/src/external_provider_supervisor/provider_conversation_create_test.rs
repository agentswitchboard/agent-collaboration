use super::*;
use crate::{
    ExternalProviderLaunchBinding, ExternalProviderStartup, ProviderSessionAccountPinStore,
    external_provider_supervisor::AdmissionTestPause,
    provider_startup_composition::{compose_provider_startup, resolve_account_cli_paths},
};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationOperationFailureKind, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, OperationId, ProviderRequestedPolicy,
    ProviderRequestedSettings, RouterAccess,
};
use collaboration_protocol::{ConversationOperationSettlement, SessionRef};
use collaboration_runtime::new_service_uuid;
use std::{os::unix::fs::PermissionsExt, sync::atomic::Ordering};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    CreditUsagePolicy, HarnessAuthMethod, PrincipalSlotId, ProfileAdminStatus,
};
use tokio::sync::{Mutex, oneshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    Created,
    Partial,
    PinRefused,
    Retired,
    OlderSession,
}

async fn check_managed_catalog(scenario: Scenario) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let identity = new_service_uuid().unwrap();
    let store = Arc::new(Mutex::new(
        switchboard_session_store::ProviderOperationStore::open(&root.join("sessions.sqlite"))
            .await
            .unwrap(),
    ));
    // A different service cannot pin the newly recorded session.
    let service = if scenario == Scenario::PinRefused {
        new_service_uuid().unwrap()
    } else {
        identity.clone()
    };
    let pins = ProviderSessionAccountPinStore::new(
        store.clone(),
        service,
        String::from(identity.clone()).parse().unwrap(),
    );
    let mut args = vec![
        node_test_fixture::fixture_program("permission-mode-agent.ts")
            .display()
            .to_string(),
        root.join("receipt.json").display().to_string(),
        "claude".into(),
        "grants-directories".into(),
    ];
    if scenario == Scenario::Partial {
        args.extend(["offer-fast".to_owned(), "refuse-fast-once".to_owned()]);
    }
    let mut binding =
        ExternalProviderLaunchBinding::claude(node_test_fixture::node_executable().unwrap(), args)
            .unwrap();
    codex_router_test_support::global_claude_fixture::declare_signed_in_claude_fixture(
        &root,
        &mut binding.launch.environment,
    )
    .unwrap();
    if scenario == Scenario::OlderSession {
        binding.launch.environment.extend([
            (
                "ANTHROPIC_BASE_URL".into(),
                "http://127.0.0.1:9/anthropic".into(),
            ),
            ("ANTHROPIC_AUTH_TOKEN".into(), "proxy-canary".into()),
        ]);
    }
    let mut providers = vec![ExternalProviderStartup::Launch(binding)];
    let accounts = crate::harness_accounts_composition::compose_host_accounts(
        &root,
        &crate::HarnessDefaultHomes::beside_codex_home(&root.join("codex")).unwrap(),
        clock.clone(),
        pins,
        Arc::default(),
        resolve_account_cli_paths(&mut providers).unwrap(),
    )
    .await
    .unwrap();
    let owner: workspace_ids::PersonId = String::from(AccountProfileId::new_v7(1, [2; 10]))
        .parse()
        .unwrap();
    accounts
        .controller()
        .store()
        .save_profile(&AccountProfile {
            profile_id: AccountProfileId::new_v7(1, [1; 10]),
            label: "managed".to_owned().try_into().unwrap(),
            harness: AccountHarnessKind::Claude,
            owner_person_id: owner.clone(),
            auth_method: HarnessAuthMethod::OAuth,
            local_principal_digest: None,
            admin_status: ProfileAdminStatus::Enabled,
            credit_usage_policy: CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            principal_slot_id: Some(PrincipalSlotId::new_v7(1, [3; 10])),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let log = switchboard_session_events::SessionLogWriter::open_running_for_test(
        &root.join(switchboard_session_events::SESSION_LOG_FILE_NAME),
        clock.clone(),
    )
    .await
    .unwrap();
    let startup = compose_provider_startup(
        providers,
        Some(accounts),
        Some(owner),
        log,
        Some(store.clone()),
        &identity,
        &identity,
        &[],
        None,
        Arc::new(collaboration_service::SessionMcpTokenRegistry::new()),
        clock.clone(),
    )
    .await
    .unwrap();
    let endpoint = startup.endpoints[0].endpoint.clone();
    let host = startup
        .supervisor
        .as_ref()
        .expect("managed Switchboard supervisor");
    assert!(
        host.pool_for_test(&endpoint)
            .is_some_and(|entry| entry.managed_topology().is_some()),
        "managed Switchboard startup: {:?}",
        startup.endpoints[0].availability
    );
    let pool = host.pool_for_test(&endpoint).unwrap();
    assert!(
        pool.live_doors().is_empty(),
        "no session needs a worker yet"
    );
    let operation_id = OperationId::generate();
    let mut requester = crate::external_provider_supervisor::tests::requester();
    requester.endpoint.service_id = identity;
    let (entered, paused) = oneshot::channel();
    let (resume, release) = oneshot::channel();
    if scenario == Scenario::Retired {
        *host
            .controller
            .test_state()
            .catalog_lookup_pause
            .lock()
            .unwrap() = Some(AdmissionTestPause { entered, release });
    }
    host.create_unregistered_for_test(ConversationCreateRequest {
        session_kind: None,
        operation_id: operation_id.clone(),
        endpoint: endpoint.clone(),
        generation: None,
        working_directory: root.display().to_string().try_into().unwrap(),
        created_by: requester.clone().into(),
        approver: requester.into(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WorkspaceWrite,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("plan".into()),
            fast: (scenario == Scenario::Partial).then(|| "false".into()),
            ..Default::default()
        }),
        work_roots: vec![],
        target_machine_id: None,
        full_access_approval_id: None,
    })
    .await
    .unwrap();
    let mut waiting = host.wait(ConversationOperationWaitRequest {
        operation_id,
        timeout_seconds: 30.try_into().unwrap(),
    });
    if scenario == Scenario::Retired {
        tokio::select! {result=paused=>result.unwrap(),early=&mut waiting=>panic!("settled before lookup: {early:?}")}
        let target = SessionRef {
            endpoint,
            session_id: "fixture-session-1".to_owned().try_into().unwrap(),
        };
        let live = host
            .controller
            .test_state()
            .for_session(&target)
            .expect("session already placed");
        live.retirement.cancel();
        assert!(host.controller.test_state().for_session(&target).is_none());
        resume.send(()).unwrap();
    }
    let result = waiting.await;
    if scenario == Scenario::Created {
        let endpoint = &startup.endpoints[0].endpoint;
        let door = pool.live_doors().pop().unwrap();
        check_workspace_plugins(&root, &door.owners, &host.services.fixture_store, endpoint).await;
    }
    let recorded = host
        .controller
        .test_state()
        .settings_catalogs
        .lock()
        .await
        .clone();
    let writes = host
        .controller
        .test_state()
        .catalog_writes
        .load(Ordering::Relaxed);
    if scenario == Scenario::OlderSession {
        let target = SessionRef {
            endpoint: startup.endpoints[0].endpoint.clone(),
            session_id: "fixture-session-1".to_owned().try_into().unwrap(),
        };
        check_older_session_stop(host, &store, &target, &clock).await;
    }
    if scenario == Scenario::PinRefused {
        let created = SessionRef {
            endpoint: startup.endpoints[0].endpoint.clone(),
            session_id: "fixture-session-1".to_owned().try_into().unwrap(),
        };
        let placed = host.controller.test_state().for_session(&created);
        assert!(
            placed.is_none(),
            "a failed create left its session on the worker"
        );
    }
    host.shutdown().await.unwrap();
    if scenario == Scenario::PinRefused {
        let failure = result.unwrap_err();
        assert_eq!(failure.stage, ConversationOperationFailureStage::Settlement);
        assert_eq!(failure.effect, ProviderOperationEffect::Applied);
        assert!(
            String::from(failure.message).contains("could not be placed on its Claude account")
        );
        assert_eq!(writes, 0);
        assert!(recorded.is_empty());
        return;
    }
    let ConversationOperationWaitOutput::Available { settlement } = result.unwrap().output else {
        panic!("missing settlement")
    };
    let target = match (scenario, settlement) {
        (
            Scenario::Partial,
            ConversationOperationSettlement::CreatedWithoutSettings { target, .. },
        ) => target,
        (
            Scenario::Created | Scenario::Retired | Scenario::OlderSession,
            ConversationOperationSettlement::Created { target, .. },
        ) => target,
        (_, other) => panic!("{scenario:?}: unexpected settlement {other:?}"),
    };
    if scenario == Scenario::Retired {
        assert_eq!(writes, 0);
        assert!(recorded.is_empty());
    } else {
        assert_eq!(writes, 1);
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            recorded[&target].effective_settings().mode.as_deref(),
            Some("plan")
        );
    }
}

async fn check_workspace_plugins(
    root: &std::path::Path,
    owners: &crate::session_owner_door::SessionOwnerDoor,
    store: &Mutex<switchboard_session_store::ProviderOperationStore>,
    endpoint: &collaboration_protocol::EndpointRef,
) {
    use switchboard_session_store_contracts::{
        ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
        ProviderSessionBinding, ProviderSessionRecord, StoredHarness, StoredSessionKind,
    };
    use switchboard_workspace_extensions::skill_projection::{
        sync_workspace_bundle, workspace_skill_bundle_digest,
    };
    let workspace: workspace_ids::WorkspaceId =
        "019f0000-0000-7000-8000-00000000d9ff".parse().unwrap();
    sync_workspace_bundle(
        root,
        &workspace,
        &switchboard_account_contracts::WorkspaceSkillBundle {
            revision: 1,
            skills: vec![],
            expected_digest: workspace_skill_bundle_digest(&[]).unwrap(),
        },
    )
    .unwrap();
    let plugin = root.join("workspace-plugins").join(workspace.as_str());
    let mut setup = provider_session_machines::harness_lifecycle::OpenSetup {
        cwd: root.to_owned(),
        scratch_folder: None,
        work_roots: Default::default(),
        workspace_plugin_paths: Vec::new(),
        mcp_session_auth: None,
    };
    owners
        .prepare_workspace_plugins(&mut setup, Some(&workspace))
        .await
        .unwrap();
    assert_eq!(setup.workspace_plugin_paths, std::slice::from_ref(&plugin));
    assert!(setup.work_roots.roots.is_empty());
    owners
        .prepare_workspace_plugins(&mut setup, None)
        .await
        .unwrap();
    assert!(setup.workspace_plugin_paths.is_empty());

    let target = SessionRef {
        endpoint: endpoint.clone(),
        session_id: "workspace-plugin-restore".to_owned().try_into().unwrap(),
    };
    let resolver = owners.workspace_plugins().unwrap();
    assert!(resolver.restore_paths(&target).await.unwrap().is_empty());
    let record = ProviderSessionRecord {
        account_profile_id: None,
        target: target.clone(),
        desired_state: Default::default(),
        antigravity_account_id: None,
        working_directory: root.display().to_string().try_into().unwrap(),
        created_by: target.clone().into(),
        approver: target.clone().into(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WorkspaceWrite,
        },
        updated_at_ms: 1,
        resume: Default::default(),
    };
    let attachment = ProviderRegistrationAttachment {
        machine_id: String::from(endpoint.service_id.clone()).parse().unwrap(),
        enrollment_id: "019f0000-0000-7000-8000-00000000d901".parse().unwrap(),
        organization_id: "019f0000-0000-7000-8000-00000000d902".parse().unwrap(),
        workspace_id: workspace,
    };
    let launch = ProviderRegistrationLaunch {
        central_grant_origin: false,
        agent_program: StoredHarness::Claude,
        session_kind: StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    };
    store
        .lock()
        .await
        .record_provider_launch(&record, &attachment, &launch)
        .await
        .unwrap();
    assert!(resolver.restore_paths(&target).await.is_err());
    let binding =
        ProviderSessionBinding::new("019f0000-0000-7000-8000-00000000d903".parse().unwrap());
    store
        .lock()
        .await
        .save_provider_registration(&target, &attachment, &binding, 2)
        .await
        .unwrap();
    assert_eq!(
        resolver.restore_paths(&target).await.unwrap(),
        std::slice::from_ref(&plugin)
    );
    std::fs::write(plugin.join("manifest.json"), "{}").unwrap();
    assert!(resolver.restore_paths(&target).await.is_err());
    assert!(
        owners
            .prepare_workspace_plugins(&mut setup, Some(&attachment.workspace_id))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn managed_catalog_created() {
    check_managed_catalog(Scenario::Created).await;
}
#[tokio::test]
async fn managed_catalog_partial_settings() {
    check_managed_catalog(Scenario::Partial).await;
}
#[tokio::test]
async fn managed_catalog_failed_pin() {
    check_managed_catalog(Scenario::PinRefused).await;
}
#[tokio::test]
async fn managed_catalog_retired_before_lookup() {
    check_managed_catalog(Scenario::Retired).await;
}

#[tokio::test]
async fn older_claude_worker_receives_approval_hook_and_both_workers_drain_saves() {
    check_managed_catalog(Scenario::OlderSession).await;
}

/// Open an older session after its worker died: the start waits out the crash pause.
async fn reopen_after_crash_pause(
    host: &ExternalProviderSupervisor,
    target: &SessionRef,
    clock: &router_clock::ManualClock,
) {
    use router_clock::RuntimeClock;
    let op = OperationId::generate();
    let mut reopen = Box::pin(host.controller.fence_load(target, &op));
    let pause = std::time::Duration::from_secs(1);
    tokio::select! {
        _=&mut reopen=>panic!("reopen did not wait for the crash pause"),
        ()=clock.not_due_check_now(clock.monotonic_now()+pause)=>{}
    }
    clock.advance(pause).unwrap();
    let (_, ticket) = reopen.await.unwrap();
    ticket.unwrap()().unwrap();
}

async fn check_older_session_stop(
    host: &ExternalProviderSupervisor,
    store: &Mutex<switchboard_session_store::ProviderOperationStore>,
    created: &SessionRef,
    clock: &router_clock::ManualClock,
) {
    let pool = host.pool_for_test(&created.endpoint).unwrap();
    let mut prior = store
        .lock()
        .await
        .session_record(created)
        .await
        .unwrap()
        .unwrap();
    assert!(prior.account_profile_id.is_some());
    prior.target.session_id = "older-claude".to_owned().try_into().unwrap();
    prior.account_profile_id = None;
    store.lock().await.record_session(&prior).await.unwrap();
    let applied = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = applied.clone();
    let dies_at_start = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let dies = dies_at_start.clone();
    pool.install_attachment(move |hooks| {
        hooks.approval_hook = Some(Arc::new(move |door| {
            count.fetch_add(1, Ordering::SeqCst);
            if dies.load(Ordering::SeqCst) {
                door.retirement.cancel();
            }
        }));
    });
    let before = applied.load(Ordering::SeqCst);
    assert_eq!(pool.live_doors().len(), 1);
    // The program starts and dies before the session is placed. The endpoint runs on.
    dies_at_start.store(true, Ordering::SeqCst);
    let Err(refused) = host
        .controller
        .fence_load(&prior.target, &OperationId::generate())
        .await
    else {
        panic!("a dead worker was given a session")
    };
    assert_eq!(refused.kind, ConversationOperationFailureKind::Unavailable);
    assert_eq!(
        String::from(refused.message),
        "Claude stopped right after it started. Open the session again."
    );
    assert_eq!(applied.load(Ordering::SeqCst), before + 1);
    assert_eq!(pool.live_doors().len(), 1);
    dies_at_start.store(false, Ordering::SeqCst);
    reopen_after_crash_pause(host, &prior.target, clock).await;
    assert_eq!(applied.load(Ordering::SeqCst), before + 2);
    assert_eq!(pool.live_doors().len(), 2);
    let first = host
        .controller
        .test_state()
        .for_session(&prior.target)
        .unwrap();
    first.retirement.cancel();
    assert!(
        host.controller
            .test_state()
            .for_session(&prior.target)
            .is_none()
    );
    reopen_after_crash_pause(host, &prior.target, clock).await;
    assert_eq!(applied.load(Ordering::SeqCst), before + 3);
    let replacement = host
        .controller
        .test_state()
        .for_session(&prior.target)
        .unwrap();
    assert!(!Arc::ptr_eq(&first, &replacement));
    pool.managed_topology()
        .unwrap()
        .older
        .claude_worker_for_test()
        .unwrap()
        .repeat_exit_for_test(&first);
    assert!(Arc::ptr_eq(
        &replacement,
        &host
            .controller
            .test_state()
            .for_session(&prior.target)
            .unwrap()
    ));
    drop((first, replacement));
    let owner = |target: &SessionRef| {
        let door = host.controller.test_state().for_session(target).unwrap();
        Arc::downgrade(&door.owners)
    };
    let older = owner(&prior.target);
    let managed = owner(created);
    assert!(!older.ptr_eq(&managed));
    // The agent phase has released both doors. Only the endpoint's save
    // registry keeps these owners until the separate save phase drains them.
    pool.finish_agent_work().await;
    assert!(pool.live_doors().is_empty());
    assert!(older.upgrade().is_some() && managed.upgrade().is_some());
    pool.finish_saves(&tokio_util::sync::CancellationToken::new())
        .await;
    assert!(older.upgrade().is_none() && managed.upgrade().is_none());
    let mut db = store.lock().await;
    assert_eq!(db.session_record(&prior.target).await.unwrap(), Some(prior));
    assert!(
        db.session_record(created)
            .await
            .unwrap()
            .unwrap()
            .account_profile_id
            .is_some()
    );
}
