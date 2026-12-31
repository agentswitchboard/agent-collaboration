use super::*;
use crate::{
    ExternalProviderStartup, ProviderSessionAccountPinStore,
    external_provider_supervisor::AdmissionTestPause,
    provider_startup_composition::{compose_provider_startup, resolve_account_cli_paths},
};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::ConversationOperationSettlement;
use collaboration_protocol::{
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, OperationId,
    ProviderRequestedPolicy, ProviderRequestedSettings, RouterAccess,
};
use collaboration_runtime::new_service_uuid;
use std::{os::unix::fs::PermissionsExt, sync::atomic::Ordering};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort, CredentialClass,
    CreditUsagePolicy, PrincipalSlotId, ProfileAdminStatus, ProfileHomeKind,
};
use tokio::sync::{Mutex, oneshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    Created,
    Partial,
    PinRefused,
    Retired,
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
    let binding = crate::external_provider_supervisor::claude_sdk_test::sdk_package(&root);
    let mut providers = vec![ExternalProviderStartup::Launch(Box::new(binding))];
    let accounts = crate::harness_accounts_composition::compose_host_accounts(
        &root,
        &root.join("codex"),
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
            home: ProfileHomeKind::ManagedIsolated,
            credential: CredentialClass::Personal {
                owner_person_id: owner.clone(),
            },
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
    let (host, endpoint) = if scenario == Scenario::Partial {
        // Native SDK opens apply initial settings atomically. Exercise placement of
        // a partial create with a scripted peer that can refuse the second setter.
        use crate::claude_managed_workers::{ClaudeWorkerTemplate, managed_claude_endpoint};
        let mut identity_record = crate::external_provider_supervisor::tests::binding();
        identity_record.endpoint.service_id = identity.clone();
        identity_record.endpoint.endpoint_id = "claude-local".to_owned().try_into().unwrap();
        identity_record.runtime.provider = collaboration_protocol::ProviderKind::ClaudeCode;
        let endpoint = identity_record.endpoint.clone();
        let mut launch =
            crate::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent(
                "permission-mode-agent.ts",
                vec![
                    root.join("receipt.json").display().to_string(),
                    "claude".into(),
                    "grants-directories".into(),
                    "offer-fast".into(),
                    "refuse-fast-once".into(),
                ],
            );
        let hub = Arc::new(
            switchboard_session_events::ProviderSessionEventHub::new(
                clock.clone(),
                crate::provider_test_support::registration_scope(store.clone()),
            )
            .with_session_log(log),
        );
        let ExternalProviderStartup::Launch(sdk) = providers.pop().unwrap() else {
            panic!("missing worker launch")
        };
        let template = ClaudeWorkerTemplate {
            launch: sdk.launch,
            servers: vec![],
            hub: hub.clone(),
            clock: clock.clone(),
            endpoint_id: "claude-local".into(),
        };
        let spec = crate::claude_account_startup::start_claude_under_account(
            &accounts,
            Some(&owner),
            &mut launch,
        )
        .await
        .unwrap();
        let runtime = crate::ExternalProviderRuntime::initialize(
            launch,
            Arc::new(acp_provider_adapters::StandardAcpBehavior),
            clock.clone(),
        )
        .await
        .unwrap();
        accounts.confirm_claude_startup_door_ready(&spec).unwrap();
        let mut binding = runtime.into_binding(identity_record);
        binding.claude = Some(managed_claude_endpoint(&accounts, owner, &spec, template).1);
        let host = crate::ExternalProviderSupervisor::new_with_hub(
            vec![binding],
            store.clone(),
            Some(hub),
            None,
            clock,
        )
        .unwrap();
        (Arc::new(host), endpoint)
    } else {
        let startup = compose_provider_startup(
            None,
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
            clock,
        )
        .await
        .unwrap();
        let endpoint = startup.endpoints[0].endpoint.clone();
        let host = startup.supervisor.expect("managed Switchboard supervisor");
        assert_eq!(
            host.binding(&endpoint).unwrap().transport,
            collaboration_protocol::ProviderTransport::LocalProtocol
        );
        (host, endpoint)
    };
    assert!(
        host.pool_for_test(&endpoint)
            .is_some_and(|entry| entry.claude().is_some()),
        "managed Switchboard startup failed"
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
        let sessions = store.lock().await.list_sessions(&endpoint).await.unwrap();
        assert_eq!(sessions.len(), 1);
        let target = sessions[0].target.clone();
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
            Scenario::Created | Scenario::Retired,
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
