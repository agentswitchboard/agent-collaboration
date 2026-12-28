//! Exercise the stateless listener's header checks through the Router's stdio bridge.
use super::{private_directory, structured};
use crate::api_test_harness::{ServedApi, TEST_SERVICE_ID, api_config, test_identity};
use collaboration_client::mcp_stdio_bridge::{
    RouterMcpEndpointUrl, ToolSchemaPatterns, run_mcp_stdio_bridge,
};
use collaboration_protocol::{InstallationPeerId, McpEndpoint};
use rmcp::{
    model::{CallToolRequestParams, ProtocolVersion},
    service::{ClientLifecycleMode, ClientServiceExt as _},
};
use std::sync::Arc;

#[tokio::test]
async fn discover_first_client_lists_and_calls_router_tools_over_stdio() {
    // Arrange the same installation read as the two-listener contract test.
    let directory = private_directory();
    let clock = Arc::new(router_clock::ManualClock::new(
        "2026-11-29T00:00:00Z".parse().expect("fixed instant"),
    ));
    let application = test_identity()
        .with_clock(clock.clone())
        .with_installation_peer(
            InstallationPeerId::try_from("019f0000-0000-7000-8000-000000000001".to_owned())
                .expect("installation peer"),
        )
        .expect("installation peer")
        .build();
    let config = api_config(application, directory.path());
    let api = ServedApi::tcp(&config).await;
    let endpoint =
        RouterMcpEndpointUrl::parse(&api.url(McpEndpoint::Session)).expect("session URL");
    let (stdio, bridge) = tokio::io::duplex(1 << 20);
    let (input, output) = tokio::io::split(bridge);
    let running = tokio::spawn(run_mcp_stdio_bridge(
        endpoint,
        ToolSchemaPatterns::AsServed,
        clock,
        input,
        output,
    ));

    // Act with the lifecycle Codex uses for local stdio discovery.
    let client = ()
        .serve_with_lifecycle(
            stdio,
            ClientLifecycleMode::Auto {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
                legacy_version: Some(ProtocolVersion::V_2025_06_18),
            },
        )
        .await
        .expect("server/discover through the bridge");
    let peer = client.peer_info().expect("discovery result");
    let tools = client.list_all_tools().await.expect("tools/list");
    let result = client
        .call_tool(
            CallToolRequestParams::new("installation_show").with_arguments(Default::default()),
        )
        .await
        .expect("tools/call");

    // A successful legacy fallback would still leave the discovery failure hidden.
    assert_eq!(peer.protocol_version, ProtocolVersion::V_2026_07_28);
    assert!(tools.iter().any(|tool| tool.name == "installation_show"));
    assert_eq!(result.is_error, Some(false), "{result:?}");
    assert_eq!(structured(&result)["serviceId"], TEST_SERVICE_ID);

    client.cancel().await.expect("close rmcp client");
    running.await.expect("bridge task").expect("clean EOF");
    api.stop().await;
}
