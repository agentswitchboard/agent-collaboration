use super::*;
use codex_router_host::{ExternalProviderLaunchBinding, ExternalProviderStartup};
use collaboration_client::CollaborationClient;
use collaboration_protocol::EndpointAvailability;
use switchboard_account_store::AccountStore;

#[tokio::test]
async fn cursor_startup_observes_real_child_environment_and_initialization() {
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
async fn bare_cursor_executable_on_binding_path_is_used_for_probe_and_launch() {
    check_cursor_startup("bare").await;
}

#[tokio::test]
async fn missing_bare_cursor_executable_is_reported_before_account_probe() {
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
        p.credential = CredentialClass::Personal {
            owner_person_id: String::from(key(8)).parse().unwrap(),
        };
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
        vec![ExternalProviderStartup::Launch(Box::new(binding))],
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
        matches!(case, "enabled" | "disabled" | "bare"),
        "{case} {:?}",
        endpoint.availability
    );
    assert_eq!(
        receipt.exists(),
        matches!(case, "enabled" | "disabled" | "fail" | "bare"),
        "{case}"
    );
    if case == "missing-cli" {
        assert!(
            matches!(&endpoint.availability, EndpointAvailability::Unavailable{reason,..}
                if String::from(reason.clone())=="Cursor executable 'nonexistent-cursor-agent-xyz' was not found on PATH"),
            "{:?}",
            endpoint.availability
        );
        assert!(!root.join("harness-profiles/cursor").exists());
    }
    if receipt.exists() {
        let data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
        assert_eq!(
            data.get("leaked").and_then(serde_json::Value::as_bool),
            Some(!enabled)
        );
        if enabled {
            let home = root
                .join("harness-profiles/cursor")
                .join(String::from(p.profile_id));
            assert_eq!(data.get("HOME").unwrap(), &serde_json::json!(home));
            assert_eq!(
                data.get("XDG_CONFIG_HOME").unwrap(),
                &serde_json::json!(home.join("xdg-config"))
            );
            assert_eq!(
                data.get("XDG_DATA_HOME").unwrap(),
                &serde_json::json!(home.join("xdg-data"))
            );
            assert_eq!(data.get("NO_OPEN_BROWSER").unwrap(), "1");
            assert_eq!(data.get("PATH").unwrap(), &serde_json::json!(path));
            assert_eq!(
                data.get("args").unwrap(),
                &serde_json::json!(["--plugin-dir", home.join("plugins"), "acp", case])
            );
            let accounts = runtime.harness_accounts().unwrap();
            assert_eq!(
                accounts
                    .is_cursor_epoch_alive(p.profile_id, DoorEpoch::initial().next().unwrap())
                    .unwrap(),
                available
            );
            assert_eq!(
                accounts.cursor_runtime_status(p.profile_id).unwrap(),
                if available {
                    (true, None)
                } else {
                    (false, Some(1100))
                }
            );
        } else {
            assert_eq!(data.get("HOME").unwrap(), "/foreign");
            assert_eq!(
                data.get("args").unwrap(),
                &serde_json::json!(["--plugin-dir", "/foreign", "acp", case])
            );
        }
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
            (false, Some(1100))
        );
    }
    runtime.shutdown().await.unwrap();
}
