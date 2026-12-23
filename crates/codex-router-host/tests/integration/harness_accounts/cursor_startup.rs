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
        let mut f = Fixture::new().await;
        f.scope.harness = AccountHarnessKind::Cursor;
        let root = f.root.canonicalize().unwrap();
        let (service, dir) = isolated();
        let receipt = root.join("receipt.json");
        let executable = root.join("agent.ts");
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
        let mut binding = ExternalProviderLaunchBinding::cursor(
            executable,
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
            ("PATH".into(), "/usr/bin:/bin".into()),
        ];
        assert!(!format!("{binding:?}").contains("CURSOR_API_KEY"));
        let runtime = CollaborationRuntime::start_with_account_providers(
            CollaborationRuntimeInputs {
                mcp_stdio_bridge: None,
                directory: dir,
                codex_home: root.join("codex"),
                backend_socket: root.join("backend.sock"),
                mcp_bind: "127.0.0.1:0".parse().unwrap(),
                native_schema: None,
                peer_registry_directory: Some(root.join("peers")),
                remote_control_server_name: None,
                owner_human_id: (case != "no-owner").then(|| {
                    message_board::HumanId::try_from(f.owner.as_str().to_owned()).unwrap()
                }),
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
            matches!(case, "enabled" | "disabled"),
            "{case} {:?}",
            endpoint.availability
        );
        assert_eq!(
            receipt.exists(),
            matches!(case, "enabled" | "disabled" | "fail"),
            "{case}"
        );
        if receipt.exists() {
            let data: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
            assert_eq!(data["leaked"], !enabled);
            if enabled {
                let home = root
                    .join("harness-profiles/cursor")
                    .join(String::from(p.profile_id));
                assert_eq!(data["HOME"], serde_json::json!(home));
                assert_eq!(
                    data["XDG_CONFIG_HOME"],
                    serde_json::json!(home.join("xdg-config"))
                );
                assert_eq!(
                    data["XDG_DATA_HOME"],
                    serde_json::json!(home.join("xdg-data"))
                );
                assert_eq!(data["NO_OPEN_BROWSER"], "1");
                assert_eq!(data["PATH"], "/usr/bin:/bin");
                assert_eq!(
                    data["args"],
                    serde_json::json!(["--plugin-dir", home.join("plugins"), "acp", case])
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
                assert_eq!(data["HOME"], "/foreign");
                assert_eq!(
                    data["args"],
                    serde_json::json!(["--plugin-dir", "/foreign", "acp", case])
                );
            }
        }
        if case == "enabled" {
            node_test_fixture::release_fixture(&receipt, ".retire").unwrap();
            // Endpoint retirement is the observable completion of the Host's exit handler.
            let mut retired = false;
            for _ in 0..100 {
                let inventory = client.list_endpoints().await.unwrap();
                if inventory.endpoints.iter().any(|e| {
                    e.endpoint == endpoint.endpoint
                        && matches!(e.availability, EndpointAvailability::Unavailable { .. })
                }) {
                    retired = true;
                    break;
                }
                tokio::task::yield_now().await;
            }
            assert!(retired, "Cursor child exit was not published");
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
}
