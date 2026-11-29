use super::HarnessMcpEndpoints;
use acp_client_runtime::McpHttpServer;
use collaboration_protocol::{McpEndpoint, McpEndpointSelectors, McpSelector, McpTransport};

fn urls() -> McpEndpointSelectors {
    let selector = |endpoint: McpEndpoint| McpSelector {
        transport: McpTransport::StreamableHttp,
        url: format!("http://127.0.0.1:18788{}", endpoint.path()),
    };
    McpEndpointSelectors {
        session: selector(McpEndpoint::Session),
        coordination: selector(McpEndpoint::Coordination),
        workspace: selector(McpEndpoint::Workspace),
    }
}

#[test]
fn a_default_harness_gets_exactly_the_three_named_servers() {
    // Arrange
    let endpoints = HarnessMcpEndpoints::default();

    // Act
    let servers = endpoints.servers(&urls());

    // Assert
    assert_eq!(
        servers,
        vec![
            McpHttpServer::new("router-session", "http://127.0.0.1:18788/mcp/session"),
            McpHttpServer::new(
                "router-coordination",
                "http://127.0.0.1:18788/mcp/coordination"
            ),
            McpHttpServer::new("router-workspace", "http://127.0.0.1:18788/mcp/workspace"),
        ]
    );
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
    let servers = endpoints.servers(&urls());

    // Assert
    assert_eq!(
        servers,
        vec![
            McpHttpServer::new("router-workspace", "http://127.0.0.1:18788/mcp/workspace"),
            McpHttpServer::new("router-session", "http://127.0.0.1:18788/mcp/session"),
        ]
    );
}
