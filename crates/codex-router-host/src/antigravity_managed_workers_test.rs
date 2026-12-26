use super::*;
use crate::{
    external_provider_supervisor::ManagedWorkerStarter as _, managed_worker_start::ManagedWorkers,
};
use collaboration_protocol::{
    CodexGeneration, EndpointRef, ProviderBindingId, ProviderBindingIdentity, ProviderKind,
    ProviderRuntimeIdentity, ProviderTransport,
};
use collaboration_runtime::new_service_uuid;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

#[tokio::test]
async fn api_key_worker_is_ready_only_after_acp_authenticates_without_environment_keys() {
    check_api_key_worker(false).await;
}

#[tokio::test]
async fn an_antigravity_cli_probe_cannot_override_an_acp_authentication_refusal() {
    check_api_key_worker(true).await;
}

async fn check_api_key_worker(refuse: bool) {
    use std::os::unix::fs::PermissionsExt;
    use switchboard_account_contracts::{
        AccountHarnessKind, AccountProfile, AccountProfileStorePort, HarnessAuthMethod,
        PrincipalSlotId, ProfileAdminStatus,
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let executable = root.join("agy");
    let receipt = root.join("auth-receipt");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/integration/harness_accounts/agy-acp-agent.ts");
    node_test_fixture::write_node_fixture(
        &executable,
        fixture.to_str().unwrap(),
        &serde_json::json!({"receipt":receipt, "refuse": refuse}),
    )
    .unwrap();
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let identity = new_service_uuid().unwrap();
    let store = ProviderOperationStore::open(&root.join("sessions.sqlite"))
        .await
        .unwrap();
    let store = Arc::new(Mutex::new(store));
    let pins = crate::ProviderSessionAccountPinStore::new(
        store.clone(),
        identity.clone(),
        String::from(identity.clone()).parse().unwrap(),
    );
    let accounts = crate::harness_accounts_composition::compose_host_accounts(
        &root,
        &root.join(".codex"),
        clock.clone(),
        pins,
        Arc::default(),
        Default::default(),
    )
    .await
    .unwrap();
    let profile = AccountProfile {
        profile_id: AccountProfileId::new_v7(10, [1; 10]),
        label: "managed".to_owned().try_into().unwrap(),
        harness: AccountHarnessKind::Antigravity,
        owner_person_id: String::from(AccountProfileId::new_v7(10, [2; 10]))
            .parse()
            .unwrap(),
        auth_method: HarnessAuthMethod::ApiKey,
        local_principal_digest: None,
        admin_status: ProfileAdminStatus::Enabled,
        credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: 10,
        updated_at_ms: 10,
        principal_slot_id: Some(PrincipalSlotId::new_v7(10, [3; 10])),
    };
    accounts
        .controller()
        .store()
        .save_profile(&profile)
        .await
        .unwrap();
    let key = switchboard_credential_custody::HarnessToken::copy_from("fixture-api-key").unwrap();
    accounts
        .antigravity
        .adapter()
        .seal_gemini_api_key(&profile, &key)
        .await
        .unwrap();

    let endpoint = EndpointRef {
        service_id: identity.clone(),
        endpoint_id: "antigravity-local".to_owned().try_into().unwrap(),
    };
    let mut launch =
        crate::ExternalProviderLaunchBinding::antigravity(executable, vec!["acp".into()])
            .unwrap()
            .launch;
    launch.environment.extend([
        ("GEMINI_API_KEY".into(), "configured-key".into()),
        ("GOOGLE_API_KEY".into(), "configured-key".into()),
    ]);
    let workers = ManagedWorkers {
        accounts: accounts.clone(),
        program: AntigravityProgram {
            accounts: accounts.clone(),
            owner: profile.owner_person_id.clone(),
        },
        template: WorkerTemplate {
            provider: ProviderKind::Antigravity,
            launch,
            servers: Vec::new(),
            hub: Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
                clock.clone(),
                crate::provider_test_support::registration_scope(store),
            )),
            hub_endpoint: serde_json::from_value(serde_json::to_value(&endpoint).unwrap()).unwrap(),
            clock,
            endpoint_id: "antigravity-local".to_owned(),
            has_stdio_bridge: false,
        },
    };
    let binding = ProviderBindingIdentity {
        endpoint,
        binding_id: ProviderBindingId::try_from("api-key-worker".to_owned()).unwrap(),
        runtime: ProviderRuntimeIdentity {
            provider: ProviderKind::Antigravity,
            runtime_name: "agy".to_owned().try_into().unwrap(),
            runtime_version: None,
        },
        transport: ProviderTransport::StdioAcp,
        generation: CodexGeneration {
            service_epoch: identity,
            generation: 1.try_into().unwrap(),
        },
        capabilities: vec![collaboration_protocol::ProviderCapability {
            name: collaboration_protocol::ProviderCapabilityName::Prompt,
            status: collaboration_protocol::ProviderCapabilityStatus::Supported,
            evidence: collaboration_protocol::ProviderCapabilityEvidence::Advertised,
        }]
        .try_into()
        .unwrap(),
    };
    let started = workers
        .start_worker(profile.profile_id, binding, Default::default())
        .await;
    assert_eq!(
        std::fs::read_to_string(receipt).unwrap(),
        "authenticated request received"
    );
    let state = accounts.antigravity_door_state(profile.profile_id).unwrap();
    use switchboard_account_machines::RuntimeState;
    if refuse {
        let refusal = format!("{:?}", started.err().unwrap());
        assert!(!refusal.contains("fixture-api-key"), "{refusal}");
        assert!(matches!(state, Some(RuntimeState::Unhealthy { .. })));
    } else {
        let (binding, epoch) = started.map_err(|error| format!("{error:?}")).unwrap();
        assert_eq!(state, Some(RuntimeState::Ready { epoch }));
        binding.stop_for_test().await;
    }
}
