//! A machine list against a real Router serving the split endpoints: an `mcpUrl` on
//! `/mcp/session` reads that Router's inventory, and the retired single `/mcp`, which the
//! Router answers 404, is refused when the list is read, naming the address to use.

use agent_session_inventory::sessions::{
    RouterRegistryError, RouterRegistryRead,
    configured_inventory_transport::ConfiguredInventoryClient,
    router_connection_registry::read_router_registry,
};
use collaboration_protocol::{EndpointDescription, EndpointRef, RouterExecutableRelation};
use collaboration_service::ApplicationFixture;
use std::{path::Path, sync::Arc};
use tokio_util::sync::CancellationToken;

const SERVICE_ID: &str = "00000000-0000-4000-8000-000000000001";
const SERVICE_EPOCH: &str = "00000000-0000-4000-8000-000000000009";

/// The production collaboration API, all three endpoints, on a loopback listener.
struct SplitRouter {
    session_url: String,
    endpoint: EndpointRef,
    shutdown: CancellationToken,
    serving: tokio::task::JoinHandle<std::io::Result<()>>,
    _directory: tempfile::TempDir,
}

#[expect(
    clippy::expect_used,
    reason = "A Router fixture that cannot start fails the test."
)]
impl SplitRouter {
    async fn start() -> Self {
        // The inventory client needs the TLS provider every process entry installs first.
        switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
        let endpoint: EndpointRef = serde_json::from_value(
            serde_json::json!({"serviceId": SERVICE_ID, "endpointId": "codex-local"}),
        )
        .expect("endpoint");
        let description: EndpointDescription = serde_json::from_value(serde_json::json!({
            "endpoint": endpoint, "label": "Split Router", "availability": {"state": "unprobed"},
            "channels": [{"kind": "nativeCodex", "transport": "unixWebSocket", "path": "native.sock",
                "schemaDigest": null, "generation": null}]
        }))
        .expect("endpoint description");
        let application = ApplicationFixture::new(SERVICE_ID, SERVICE_EPOCH)
            .expect("application")
            .with_endpoints(vec![description])
            .expect("endpoints")
            .build();
        let directory = tempfile::tempdir_in("/tmp").expect("service directory");
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("loopback listener");
        let address = listener.local_addr().expect("listener address");
        let shutdown = CancellationToken::new();
        let api = collaboration_mcp::collaboration_api_router(
            &collaboration_mcp::CollaborationApiConfig {
                application,
                service_directory: directory.path().to_owned(),
                native_definitions: None,
                router_executable_check: Arc::new(
                    collaboration_mcp::FixedRouterExecutableRelation(
                        RouterExecutableRelation::Match,
                    ),
                ),
                mcp_token_authenticator: None,
                connectors: None,
                session_read: None,
                concurrent_requests: collaboration_mcp::DEFAULT_CONCURRENT_REQUESTS,
                shutdown: shutdown.clone(),
            },
            collaboration_mcp::CollaborationApiListener::LoopbackTcp {
                allow_switchboard_ticket: true,
                address,
                proxy_authority: None,
            },
        );
        let serving = tokio::spawn(collaboration_mcp::serve_collaboration_api(
            listener,
            api,
            shutdown.clone(),
        ));
        Self {
            session_url: format!(
                "http://{address}{}",
                collaboration_protocol::SESSION_MCP_PATH
            ),
            endpoint,
            shutdown,
            serving,
            _directory: directory,
        }
    }

    async fn stop(self) {
        self.shutdown.cancel();
        self.serving
            .await
            .expect("the Router task")
            .expect("the Router stops cleanly");
    }
}

#[expect(
    clippy::expect_used,
    reason = "A fixture that cannot be written fails the test."
)]
fn write_machine_list(root: &Path, mcp_url: &str) {
    let document = serde_json::json!({"version": 1, "routers": [{
        "name": "Split machine",
        "connection": {"kind": "remote", "serviceId": SERVICE_ID, "mcpUrl": mcp_url}
    }]});
    std::fs::write(root.join("agent-sessions.jsonc"), document.to_string())
        .expect("machine list fixture");
}

#[tokio::test]
async fn a_session_endpoint_address_reads_the_split_router_s_inventory() {
    // Arrange
    let router = SplitRouter::start().await;
    let root = tempfile::tempdir().expect("router root");
    write_machine_list(root.path(), &router.session_url);

    // Act
    let read = read_router_registry(root.path());
    let RouterRegistryRead::Ready(registry) = read else {
        panic!("a /mcp/session address must be accepted: {read:?}")
    };
    let inventory = ConfiguredInventoryClient::new(&registry.routers[0])
        .expect("configured client")
        .inventory()
        .await
        .expect("the session endpoint serves endpoints_list");

    // Assert
    assert_eq!(
        serde_json::to_value(&inventory.service_epoch).expect("epoch"),
        serde_json::json!(SERVICE_EPOCH)
    );
    assert!(
        inventory
            .endpoints
            .iter()
            .any(|description| description.endpoint == router.endpoint),
        "the inventory lists the Router's endpoint: {inventory:?}"
    );
    router.stop().await;
}

#[tokio::test]
async fn a_retired_mcp_address_is_refused_with_the_session_endpoint_to_use() {
    // Arrange
    let router = SplitRouter::start().await;
    let retired = router
        .session_url
        .strip_suffix("/session")
        .expect("session endpoint URL")
        .to_owned();
    let root = tempfile::tempdir().expect("router root");
    write_machine_list(root.path(), &retired);

    // Act
    let served = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("HTTP client")
        .post(&retired)
        .json(&serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await
        .expect("the Router answers");
    let read = read_router_registry(root.path());

    // Assert
    assert_eq!(served.status(), reqwest::StatusCode::NOT_FOUND);
    let RouterRegistryRead::Rejected(error) = read else {
        panic!("a /mcp address must be refused: {read:?}")
    };
    assert!(
        matches!(error, RouterRegistryError::RetiredMcpPath),
        "{error:?}"
    );
    assert!(error.to_string().contains("/mcp/session"), "{error}");
    router.stop().await;
}
