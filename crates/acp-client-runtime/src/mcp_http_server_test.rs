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
                "http://127.0.0.1:9/mcp/session?schemaPatterns=re2"
            )),
            McpServer::Http(McpServerHttp::new(
                "router-workspace",
                "http://127.0.0.1:9/mcp/workspace?schemaPatterns=re2"
            )),
        ]
    );
}

#[test]
fn http_sessions_request_re2_without_losing_query_parameters_or_the_bearer() {
    use crate::McpToolSchemaPatterns::{Ecma262, Re2};

    let auth = McpSessionAuth::new("sb_mcp_test", None);
    let existing_query = "http://127.0.0.1:9/mcp/session?trace=a%2Bb";
    let already_re2 = "http://127.0.0.1:9/mcp/session?schemaPatterns=re2&trace=1";
    for (url, expected_re2) in [
        (
            existing_query,
            "http://127.0.0.1:9/mcp/session?trace=a%2Bb&schemaPatterns=re2",
        ),
        (already_re2, already_re2),
        (
            "http://127.0.0.1:9/mcp/session?#anchor",
            "http://127.0.0.1:9/mcp/session?schemaPatterns=re2#anchor",
        ),
    ] {
        let servers = RouterMcpServers::new(vec![McpHttpServer::new("router-session", url)]);
        for (patterns, expected_url) in [(Ecma262, url), (Re2, expected_re2)] {
            assert_eq!(
                servers.for_session(true, patterns, Some(&auth)),
                [McpServer::Http(
                    McpServerHttp::new("router-session", expected_url)
                        .headers(vec![HttpHeader::new("Authorization", "Bearer sb_mcp_test")])
                )]
            );
        }
    }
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

#[test]
fn http_mcp_attaches_per_session_authorization_bearer_header_without_leaking_secret() {
    let auth_a = McpSessionAuth::new(
        "sb_mcp_aaaa",
        Some(PathBuf::from("/tmp/mcp-tokens/a.token")),
    );
    let auth_b = McpSessionAuth::new(
        "sb_mcp_bbbb",
        Some(PathBuf::from("/tmp/mcp-tokens/b.token")),
    );
    assert!(!format!("{auth_a:?}").contains("sb_mcp_aaaa"));

    let session_a =
        servers().for_session(true, crate::McpToolSchemaPatterns::Ecma262, Some(&auth_a));
    let session_b =
        servers().for_session(true, crate::McpToolSchemaPatterns::Ecma262, Some(&auth_b));

    assert_eq!(
        session_a,
        [
            McpServer::Http(
                McpServerHttp::new("router-session", "http://127.0.0.1:9/mcp/session")
                    .headers(vec![HttpHeader::new("Authorization", "Bearer sb_mcp_aaaa")])
            ),
            McpServer::Http(
                McpServerHttp::new("router-workspace", "http://127.0.0.1:9/mcp/workspace")
                    .headers(vec![HttpHeader::new("Authorization", "Bearer sb_mcp_aaaa")])
            ),
        ]
    );
    assert_ne!(session_a, session_b);
}

#[test]
fn stdio_mcp_passes_bearer_token_file_path_and_never_embeds_raw_token_in_argv() {
    let auth = McpSessionAuth::new(
        "sb_mcp_secret_never_in_argv",
        Some(PathBuf::from("/var/tmp/mcp-tokens/session.token")),
    );
    let injected = servers().for_session(false, crate::McpToolSchemaPatterns::Re2, Some(&auth));
    let [McpServer::Stdio(stdio)] = injected.as_slice() else {
        panic!("expected one bridged stdio server: {injected:?}");
    };
    assert_eq!(
        stdio.args,
        [
            "mcp-stdio-bridge",
            "--re2-schema-patterns",
            "--url",
            "http://127.0.0.1:9/mcp/session",
            "--bearer-token-file",
            "/var/tmp/mcp-tokens/session.token",
        ]
    );
    assert!(
        stdio
            .args
            .iter()
            .all(|arg| !arg.contains("sb_mcp_secret_never_in_argv"))
    );
}
