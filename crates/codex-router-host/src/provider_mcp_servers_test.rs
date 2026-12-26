use super::HarnessMcpEndpoints;
use acp_client_runtime::McpHttpServer;

/// The server for `endpoint`, carrying exactly the tools that endpoint serves.
fn server(name: &str, endpoint: McpEndpoint) -> McpHttpServer {
    McpHttpServer::new(name, format!("http://127.0.0.1:18788{}", endpoint.path()))
        .with_tool_names(collaboration_mcp::endpoint_tool_names(endpoint))
}
use collaboration_protocol::McpEndpoint;

fn url(endpoint: McpEndpoint) -> String {
    format!("http://127.0.0.1:18788{}", endpoint.path())
}

#[test]
fn without_accounts_a_harness_gets_exactly_the_three_named_servers() {
    // Arrange
    let endpoints = HarnessMcpEndpoints::for_accounts(false);

    // Act
    let servers = endpoints.servers(url);

    // Assert
    assert_eq!(
        servers,
        vec![
            server("router-session", McpEndpoint::Session),
            server("router-coordination", McpEndpoint::Coordination),
            server("router-workspace", McpEndpoint::Workspace),
        ]
    );
}

#[test]
fn with_accounts_a_harness_gets_the_connectors_too_and_none_of_their_tools_is_pre_approved() {
    let servers = HarnessMcpEndpoints::for_accounts(true).servers(url);

    let (connectors, router_own) = servers.split_last().unwrap();
    assert_eq!(
        router_own,
        HarnessMcpEndpoints::for_accounts(false).servers(url)
    );
    assert_eq!(connectors.name, "agent-router-connectors");
    assert_eq!(connectors.url, "http://127.0.0.1:18788/mcp/connectors");
    assert!(connectors.tool_names.is_empty());
}

#[test]
fn a_narrowed_harness_gets_only_its_endpoints_once_each() {
    // Arrange
    let endpoints = HarnessMcpEndpoints::only([
        McpEndpoint::Workspace,
        McpEndpoint::Session,
        McpEndpoint::Workspace,
    ]);

    // Act
    let servers = endpoints.servers(url);

    // Assert
    assert_eq!(
        servers,
        vec![
            server("router-workspace", McpEndpoint::Workspace),
            server("router-session", McpEndpoint::Session),
        ]
    );
}

/// Oracle: the closed catalog of Router tools a session may be allowed
/// without a person is exactly each injected endpoint's own tools.
#[test]
fn each_server_carries_exactly_its_endpoint_s_tools() {
    let servers = HarnessMcpEndpoints::for_accounts(false).servers(url);

    for (server, endpoint) in servers.iter().zip(McpEndpoint::WITH_ROUTER_TOOLS) {
        assert!(!server.tool_names.is_empty(), "{}", server.name);
        assert_eq!(
            server.tool_names,
            collaboration_mcp::endpoint_tool_names(endpoint)
        );
    }
    assert!(
        servers[0]
            .tool_names
            .iter()
            .any(|tool| tool == "endpoints_list")
    );
}
