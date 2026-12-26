//! Cursor's ACP process keeps the pre-v2 launch in Phase 1. The account
//! registry may exist, but startup must never probe or bind a Cursor profile.
use super::*;
use codex_router_host::{ExternalProviderLaunchBinding, ExternalProviderStartup};
use collaboration_client::CollaborationClient;
use collaboration_protocol::EndpointAvailability;
use switchboard_account_store::AccountStore;

#[tokio::test]
async fn cursor_uses_the_configured_acp_launch_regardless_of_account_state() {
    for case in [
        "enabled",
        "disabled",
        "missing",
        "wrong-person",
        "fail",
        "no-owner",
    ] {
        check_cursor_startup(case).await;
    }
}

#[tokio::test]
async fn bare_cursor_executable_uses_the_binding_path_without_an_account_probe() {
    check_cursor_startup("bare").await;
}

#[tokio::test]
async fn missing_cursor_executable_is_a_provider_failure_without_an_account_probe() {
    check_cursor_startup("missing-cli").await;
}

async fn check_cursor_startup(case: &str) {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Cursor;
    let root = f.root.canonicalize().unwrap();
    let (service, dir) = isolated();
    let receipt = root.join("receipt.json");
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let executable = bin.join("agent");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/integration/harness_accounts/cursor-agent.ts");
    node_test_fixture::write_node_fixture(
        &executable,
        fixture.to_str().unwrap(),
        &serde_json::json!(receipt),
    )
    .unwrap();
    let enabled = case != "disabled";
    let mut p = f.profile(3);
    p.principal_slot_id = Some(PrincipalSlotId::new_v7(1, [1; 10]));
    if case == "wrong-person" {
        p.owner_person_id = String::from(key(8)).parse().unwrap();
    }
    if enabled && case != "missing" {
        let store = AccountStore::open(&root.join(HARNESS_ACCOUNTS_DATABASE))
            .await
            .unwrap();
        store.save_profile(&p).await.unwrap();
        store.close().await.unwrap();
    }
    let (program, path) = match case {
        "bare" => (PathBuf::from("agent"), bin),
        "missing-cli" => {
            let empty = root.join("empty");
            std::fs::create_dir(&empty).unwrap();
            (PathBuf::from("nonexistent-cursor-agent-xyz"), empty)
        }
        _ => (executable, PathBuf::from("/usr/bin:/bin")),
    };
    let mut binding = ExternalProviderLaunchBinding::cursor(
        program,
        vec![
            "--plugin-dir".into(),
            "/foreign".into(),
            "acp".into(),
            case.into(),
        ],
    )
    .unwrap();
    binding.launch.environment = vec![
        ("CURSOR_API_KEY".into(), "fixture".into()),
        ("HOME".into(), "/foreign".into()),
        ("XDG_CONFIG_HOME".into(), "/configured/config".into()),
        ("XDG_DATA_HOME".into(), "/configured/data".into()),
        ("NO_OPEN_BROWSER".into(), "0".into()),
        ("PATH".into(), path.to_str().unwrap().to_owned()),
    ];
    assert!(!format!("{binding:?}").contains("CURSOR_API_KEY"));
    let mut runtime = CollaborationRuntime::start_with_account_providers(
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: dir,
            codex_home: root.join("codex"),
            backend_socket: root.join("backend.sock"),
            mcp_bind: "127.0.0.1:0".parse().unwrap(),
            native_schema: None,
            peer_registry_directory: Some(root.join("peers")),
            remote_control_server_name: None,
            owner_human_id: (case != "no-owner")
                .then(|| message_board::HumanId::try_from(f.owner.as_str().to_owned()).unwrap()),
        },
        f.clock.clone(),
        enabled.then(|| root.clone()),
        vec![ExternalProviderStartup::Launch(binding)],
    )
    .await
    .unwrap();
    let client = CollaborationClient::connect(service.path(), "account-startup", "1")
        .await
        .unwrap();
    let inventory = client.list_endpoints().await.unwrap();
    let endpoint = inventory
        .endpoints
        .iter()
        .find(|e| String::from(e.endpoint.endpoint_id.clone()) == "cursor-local")
        .unwrap();
    let available = matches!(
        &endpoint.availability,
        EndpointAvailability::Available { .. }
    );
    assert_eq!(
        available,
        !matches!(case, "fail" | "missing-cli"),
        "{case} {:?}",
        endpoint.availability
    );
    assert_eq!(receipt.exists(), case != "missing-cli", "{case}");
    assert_eq!(
        root.join("receipt.json.authenticated").exists(),
        available,
        "{case}"
    );
    assert!(!root.join("receipt.json.probe").exists(), "{case}");
    assert!(
        !root
            .join("harness-profiles/cursor")
            .join(String::from(p.profile_id))
            .exists(),
        "{case}"
    );
    if case == "missing-cli" {
        assert!(
            matches!(&endpoint.availability, EndpointAvailability::Unavailable{reason,..}
                if String::from(reason.clone()).contains("nonexistent-cursor-agent-xyz")),
            "{:?}",
            endpoint.availability
        );
    }
    if receipt.exists() {
        let data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
        assert_eq!(
            data,
            serde_json::json!({
                "configuredKey": true,
                "HOME": "/foreign",
                "XDG_CONFIG_HOME": "/configured/config",
                "XDG_DATA_HOME": "/configured/data",
                "NO_OPEN_BROWSER": "0",
                "PATH": path,
                "args": ["--plugin-dir", "/foreign", "acp", case],
            })
        );
    }
    assert_eq!(runtime.harness_accounts().is_some(), enabled);
    if let Some(accounts) = runtime.harness_accounts() {
        assert!(
            !accounts
                .is_cursor_epoch_alive(p.profile_id, DoorEpoch::initial().next().unwrap())
                .unwrap()
        );
        assert_eq!(
            accounts.cursor_runtime_status(p.profile_id).unwrap(),
            (true, None)
        );
    }
    if case == "enabled" {
        node_test_fixture::release_fixture(&receipt, ".retire").unwrap();
        runtime
            .wait_for_provider_retirement_for_test()
            .await
            .unwrap();
        let retired = client.list_endpoints().await.unwrap();
        assert!(
            retired.endpoints.iter().any(|e| {
                e.endpoint == endpoint.endpoint
                    && matches!(e.availability, EndpointAvailability::Unavailable { .. })
            }),
            "Cursor child exit was not published"
        );
        let accounts = runtime.harness_accounts().unwrap();
        assert!(
            !accounts
                .is_cursor_epoch_alive(p.profile_id, DoorEpoch::initial().next().unwrap())
                .unwrap()
        );
        assert_eq!(
            accounts.cursor_runtime_status(p.profile_id).unwrap(),
            (true, None)
        );
    }
    runtime.shutdown().await.unwrap();
}
