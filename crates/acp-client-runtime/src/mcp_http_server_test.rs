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

    let auth = McpSessionAuth::new("sb_mcp_test");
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
fn without_http_no_servers_or_tools_are_offered_even_with_a_bridge() {
    for patterns in [
        crate::McpToolSchemaPatterns::Re2,
        crate::McpToolSchemaPatterns::Ecma262,
    ] {
        let injected = servers().for_agent(false, patterns);
        assert!(injected.servers.is_empty() && injected.router_tools.is_empty());
        assert!(
            servers()
                .for_session(false, patterns, Some(&McpSessionAuth::new("fixture")))
                .is_empty()
        );
    }
}

#[test]
fn http_mcp_attaches_per_session_authorization_bearer_header_without_leaking_secret() {
    let auth_a = McpSessionAuth::new("sb_mcp_aaaa");
    let auth_b = McpSessionAuth::new("sb_mcp_bbbb");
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
