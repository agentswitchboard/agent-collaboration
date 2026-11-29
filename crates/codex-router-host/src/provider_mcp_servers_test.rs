use super::HarnessMcpEndpoints;
use acp_client_runtime::McpHttpServer;

/// The server for `endpoint`, carrying exactly the tools that endpoint serves.
fn server(name: &str, endpoint: McpEndpoint) -> McpHttpServer {
    McpHttpServer::new(name, format!("http://127.0.0.1:18788{}", endpoint.path()))
        .with_tool_names(collaboration_mcp::endpoint_tool_names(endpoint))
}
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
            server("router-session", McpEndpoint::Session),
            server("router-coordination", McpEndpoint::Coordination),
            server("router-workspace", McpEndpoint::Workspace),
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
            server("router-workspace", McpEndpoint::Workspace),
            server("router-session", McpEndpoint::Session),
        ]
    );
}

/// Oracle: the closed catalog of Router tools a session may be allowed
/// without a person is exactly each injected endpoint's own tools.
#[test]
fn each_server_carries_exactly_its_endpoint_s_tools() {
    let servers = HarnessMcpEndpoints::default().servers(&urls());

    for (server, endpoint) in servers.iter().zip(McpEndpoint::ALL) {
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
