//! Fail-fast fixture assertions at the Host endpoint boundary.

use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderStartup,
};
use collaboration_client::CollaborationClient;
use collaboration_protocol::{EndpointAvailability, EndpointDescription, ObservationTimestamp};
use std::{os::unix::fs::PermissionsExt as _, path::Path};

fn runtime_inputs(directory: &Path) -> CollaborationRuntimeInputs {
    CollaborationRuntimeInputs {
        mcp_stdio_bridge: None,
        directory: directory.to_owned(),
        codex_home: directory.to_owned(),
        backend_socket: directory.join("backend.sock"),
        mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        native_schema: None,
        peer_registry_directory: None,
        remote_control_server_name: None,
        owner_human_id: None,
    }
}

#[expect(clippy::expect_used, reason = "Fail malformed fixed fixtures.")]
fn fixture_provider(directory: &Path) -> std::path::PathBuf {
    let executable = directory.join("fixture-provider.ts");
    node_test_fixture::write_node_fixture(
        &executable,
        "host-composition-agent.ts",
        &serde_json::json!({"mode":"startup","authentication":"cursor_login"}),
    )
    .expect("write fixture provider");
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700))
        .expect("make fixture executable");
    executable
}

#[expect(clippy::expect_used, reason = "Fail malformed fixed fixtures.")]
fn endpoint<'a>(endpoints: &'a [EndpointDescription], id: &str) -> &'a EndpointDescription {
    endpoints
        .iter()
        .find(|endpoint| String::from(endpoint.endpoint.endpoint_id.clone()) == id)
        .expect("named endpoint")
}

#[tokio::test]
async fn missing_executable_isolated_from_other_provider_and_codex() {
    let root = tempfile::tempdir().expect("router root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private root");
    let cursor = fixture_provider(root.path());

    let mut runtime = CollaborationRuntime::start_with_external_providers(
        runtime_inputs(root.path()),
        vec![
            ExternalProviderStartup::Launch(Box::new({
                let mut binding = ExternalProviderLaunchBinding::claude(
                    root.path().join("missing-node"),
                    Vec::new(),
                )
                .expect("Claude binding");
                codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
                    root.path(),
                    &mut binding.launch.environment,
                )
                .expect("declare test-owned global Claude executable");
                binding
            })),
            ExternalProviderStartup::Launch(Box::new(
                ExternalProviderLaunchBinding::cursor(cursor, Vec::new()).expect("Cursor binding"),
            )),
        ],
    )
    .await
    .expect("Host survives one unavailable provider");
    runtime
        .backend_ready(
            ObservationTimestamp::try_from("2026-09-24T12:00:00Z".to_owned()).expect("timestamp"),
            None,
        )
        .await
        .expect("Codex endpoint ready");
    let client = CollaborationClient::connect(root.path(), "startup-isolation", "1")
        .await
        .expect("collaboration API client");
    let inventory = client.list_endpoints().await.expect("endpoint inventory");

    assert!(
        !endpoint(&inventory.endpoints, "codex-local")
            .channels
            .is_empty()
    );
    assert!(matches!(
        endpoint(&inventory.endpoints, "cursor-local").availability,
        EndpointAvailability::Available { .. }
    ));
    let [collaboration_protocol::ChannelDescription::ExternalProvider { binding_id, .. }] =
        endpoint(&inventory.endpoints, "cursor-local")
            .channels
            .as_slice()
    else {
        panic!("a launched provider publishes one binding channel")
    };
    assert_eq!(
        uuid::Uuid::parse_str(&String::from(binding_id.clone()))
            .expect("provider binding id")
            .get_version_num(),
        7,
        "the Host mints provider binding ids as UUIDv7"
    );
    let claude = endpoint(&inventory.endpoints, "claude-local");
    assert!(claude.channels.is_empty());
    assert!(
        !root
            .path()
            .join("router-sessions/claude-local.sock")
            .exists()
    );
    assert!(
        root.path()
            .join("router-sessions/cursor-local.sock")
            .exists()
    );
    let EndpointAvailability::Unavailable { reason, fix, .. } = &claude.availability else {
        panic!("missing executable must be unavailable")
    };
    assert!(String::from(reason.clone()).contains("missing-node"));
    assert!(String::from(fix.clone().expect("fix")).contains("--claude-sdk-path"));
    runtime.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn failed_initialize_isolated_from_other_provider() {
    let root = tempfile::tempdir().expect("router root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private root");
    let cursor = fixture_provider(root.path());
    let sdk = crate::provider_fixture_launch::sdk_package(
        root.path(),
        "throw new Error('fixture SDK failed to initialize');",
    );

    let runtime = CollaborationRuntime::start_with_external_providers(
        runtime_inputs(root.path()),
        vec![
            ExternalProviderStartup::Launch(Box::new({
                let mut binding = ExternalProviderLaunchBinding::claude(
                    node_test_fixture::node_executable().expect("fixture Node"),
                    Vec::new(),
                )
                .expect("Claude binding");
                codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
                    root.path(),
                    &mut binding.launch.environment,
                )
                .expect("declare test-owned global Claude executable");
                binding.launch.environment.push((
                    "SWITCHBOARD_CLAUDE_SDK_PATH".into(),
                    sdk.to_string_lossy().into_owned(),
                ));
                binding
            })),
            ExternalProviderStartup::Launch(Box::new(
                ExternalProviderLaunchBinding::cursor(cursor, Vec::new()).expect("Cursor binding"),
            )),
        ],
    )
    .await
    .expect("Host survives initialization failure");
    let client = CollaborationClient::connect(root.path(), "initialize-isolation", "1")
        .await
        .expect("collaboration API client");
    let inventory = client.list_endpoints().await.expect("endpoint inventory");

    assert!(matches!(
        endpoint(&inventory.endpoints, "claude-local").availability,
        EndpointAvailability::Unavailable { .. }
    ));
    assert!(matches!(
        endpoint(&inventory.endpoints, "cursor-local").availability,
        EndpointAvailability::Available { .. }
    ));
    assert!(
        !root
            .path()
            .join("router-sessions/claude-local.sock")
            .exists()
    );
    assert!(
        root.path()
            .join("router-sessions/cursor-local.sock")
            .exists()
    );
    runtime.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn disabled_provider_is_listed_without_a_transport() {
    let root = tempfile::tempdir().expect("router root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private root");
    let cursor = fixture_provider(root.path());
    let disabled = ExternalProviderStartup::unavailable(
        collaboration_protocol::ProviderKind::ClaudeCode,
        "disabled in providers.json".to_owned(),
        "enable Claude in providers.json and restart the Host".to_owned(),
    )
    .expect("disabled endpoint");

    let runtime = CollaborationRuntime::start_with_external_providers(
        runtime_inputs(root.path()),
        vec![
            disabled,
            ExternalProviderStartup::Launch(Box::new(
                ExternalProviderLaunchBinding::cursor(cursor, Vec::new()).expect("Cursor binding"),
            )),
        ],
    )
    .await
    .expect("Host with disabled Claude");
    let client = CollaborationClient::connect(root.path(), "disabled-provider", "1")
        .await
        .expect("collaboration API client");
    let inventory = client.list_endpoints().await.expect("endpoint inventory");

    let claude = endpoint(&inventory.endpoints, "claude-local");
    assert!(claude.channels.is_empty());
    assert!(
        !root
            .path()
            .join("router-sessions/claude-local.sock")
            .exists()
    );
    assert!(
        root.path()
            .join("router-sessions/cursor-local.sock")
            .exists()
    );
    let EndpointAvailability::Unavailable { reason, fix, .. } = &claude.availability else {
        panic!("disabled provider must be unavailable")
    };
    assert_eq!(String::from(reason.clone()), "disabled in providers.json");
    assert!(fix.is_some());
    assert!(matches!(
        endpoint(&inventory.endpoints, "cursor-local").availability,
        EndpointAvailability::Available { .. }
    ));
    runtime.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn without_accounts_the_boot_worker_keeps_the_legacy_environment() {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let sdk = crate::provider_fixture_launch::sdk_package(
        root.path(),
        &format!(
            r#"export * from {};
        if (process.env.ANTHROPIC_BASE_URL !== 'http://127.0.0.1:9/anthropic' ||
            process.env.ANTHROPIC_AUTH_TOKEN !== 'proxy-canary' ||
            process.env.CLAUDE_CONFIG_DIR !== undefined ||
            !Object.keys(process.env).some(name => /^(NEXTEST|CARGO)/.test(name))) {{
            throw new Error('unexpected Claude worker environment');
        }}"#,
            serde_json::json!(crate::provider_fixture_launch::fake_sdk())
        ),
    );
    let mut binding = ExternalProviderLaunchBinding::claude(
        node_test_fixture::node_executable().unwrap(),
        Vec::new(),
    )
    .unwrap();
    codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
        root.path(),
        &mut binding.launch.environment,
    )
    .unwrap();
    binding.launch.environment.extend([
        (
            "SWITCHBOARD_CLAUDE_SDK_PATH".into(),
            sdk.display().to_string(),
        ),
        (
            "ANTHROPIC_BASE_URL".into(),
            "http://127.0.0.1:9/anthropic".into(),
        ),
        ("ANTHROPIC_AUTH_TOKEN".into(), "proxy-canary".into()),
    ]);

    let runtime = CollaborationRuntime::runtime_test_start_with_provider_clock(
        runtime_inputs(root.path()),
        vec![ExternalProviderStartup::Launch(Box::new(binding))],
        crate::provider_test_clock(),
    )
    .await
    .unwrap();
    let client = CollaborationClient::connect(root.path(), "claude-environment", "1")
        .await
        .unwrap();
    let inventory = client.list_endpoints().await.unwrap();
    assert!(matches!(
        endpoint(&inventory.endpoints, "claude-local").availability,
        EndpointAvailability::Available { .. }
    ));
    runtime.shutdown().await.unwrap();
    assert!(!root.path().join("harness-accounts.sqlite").exists());
}
