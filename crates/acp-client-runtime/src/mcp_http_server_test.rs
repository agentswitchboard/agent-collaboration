//! Oracle: D84 "MCP is crucial ... we configure it properly when starting the
//! harness, for each harness" and the Antigravity real-session record: agy
//! advertises no HTTP MCP but runs client-supplied stdio servers.
use super::*;

fn bridge() -> McpStdioBridge {
    McpStdioBridge {
        executable: PathBuf::from("/opt/codex-router"),
        arguments: vec!["mcp-stdio-bridge".to_owned()],
    }
}

fn servers() -> RouterMcpServers {
    RouterMcpServers::new(vec![
        McpHttpServer::new("router-session", "http://127.0.0.1:9/mcp/session")
            .with_stdio_bridge(bridge())
            .with_tool_names(vec!["endpoints_list".to_owned()]),
        McpHttpServer::new("router-workspace", "http://127.0.0.1:9/mcp/workspace"),
    ])
}

#[test]
fn an_agent_with_http_mcp_gets_every_server_over_http() {
    let injected = servers().for_agent(true, crate::McpToolSchemaPatterns::Re2);

    assert_eq!(
        injected.router_tools,
        [RouterMcpTool {
            server: "router-session".to_owned(),
            tool: "endpoints_list".to_owned()
        }]
    );
    assert_eq!(
        injected.servers,
        [
            McpServer::Http(McpServerHttp::new(
                "router-session",
                "http://127.0.0.1:9/mcp/session"
            )),
            McpServer::Http(McpServerHttp::new(
                "router-workspace",
                "http://127.0.0.1:9/mcp/workspace"
            )),
        ]
    );
}

#[test]
fn an_agent_without_http_mcp_gets_the_bridged_servers_over_stdio_only() {
    let injected = servers().for_agent(false, crate::McpToolSchemaPatterns::Ecma262);

    assert_eq!(injected.router_tools.len(), 1);
    assert_eq!(
        injected.servers,
        [McpServer::Stdio(
            McpServerStdio::new("router-session", "/opt/codex-router").args(vec![
                "mcp-stdio-bridge".to_owned(),
                "--url".to_owned(),
                "http://127.0.0.1:9/mcp/session".to_owned(),
            ])
        )]
    );
}

#[test]
fn an_re2_agent_s_bridge_rewrites_its_tool_schema_patterns() {
    let injected = servers().for_agent(false, crate::McpToolSchemaPatterns::Re2);

    let [McpServer::Stdio(stdio)] = injected.servers.as_slice() else {
        panic!("one bridged server: {injected:?}")
    };
    assert_eq!(
        stdio.args,
        [
            "mcp-stdio-bridge",
            "--re2-schema-patterns",
            "--url",
            "http://127.0.0.1:9/mcp/session"
        ]
    );
}
