//! Antigravity discovers the Router's HTTP tools and receives only the intended grants.
use super::acp_busy_host::{AcpBusyHost, BusyAgent, agent_frame_list};
use serde_json::{Value, json};

/// The `mcpServers` of the session the Router opened on the agent.
fn session_mcp_servers(frames: &[Value]) -> Vec<Value> {
    frames
        .iter()
        .find(|frame| frame.get("method").and_then(Value::as_str) == Some("session/new"))
        .and_then(|frame| frame.pointer("/params/mcpServers"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_sessions_carry_the_router_mcp_servers_over_http() {
    // Arrange
    let host = AcpBusyHost::start(&BusyAgent::Antigravity).await;
    let servers = session_mcp_servers(&agent_frame_list(&host.receipt));
    let channels = host.published_capabilities("antigravity-local").await;

    // Assert: the endpoint says the Router's MCP reaches it, over HTTP.
    let collaboration_mcp = channels[0]["capabilities"]
        .as_array()
        .and_then(|capabilities| {
            capabilities
                .iter()
                .find(|capability| capability["name"] == "collaborationMcp")
        })
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        collaboration_mcp,
        json!({"name":"collaborationMcp","status":"supported","evidence":"advertised"}),
        "{channels}"
    );

    // Assert: the three Router servers, each with an HTTP URL.
    let names: Vec<_> = servers
        .iter()
        .map(|server| server["name"].clone())
        .collect();
    assert_eq!(
        names,
        [
            json!("router-session"),
            json!("router-coordination"),
            json!("router-workspace")
        ],
        "unexpected MCP server names"
    );
    for server in &servers {
        assert_eq!(server["type"], "http");
        assert!(server.get("args").is_none());
    }
    let session_url = servers[0]["url"].as_str().unwrap();
    assert!(session_url.ends_with("/mcp/session?schemaPatterns=re2"));
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let call = |id: u64, method: &str, params: Value| {
        let request = client
            .post(session_url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-11-25")
            .body(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string());
        async move {
            let text = request
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .text()
                .await
                .unwrap();
            text.lines()
                .filter_map(|line| {
                    serde_json::from_str::<Value>(line.strip_prefix("data:").unwrap_or(line)).ok()
                })
                .find(|reply| reply["id"] == id)
                .unwrap()
        }
    };
    let initialized=call(1,"initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"antigravity-client","version":"v1.0.0"}})).await;
    let listed = call(2, "tools/list", json!({})).await;
    let stopped = host.shutdown().await;

    // Assert: the live endpoint answered over HTTP.
    assert_eq!(initialized["id"], 1, "{initialized}");
    assert!(
        initialized["result"]["serverInfo"].is_object(),
        "{initialized}"
    );
    assert_eq!(listed["id"], 2, "{listed}");
    let lists_router_tool = listed["result"]["tools"]
        .as_array()
        .expect("listed tools")
        .iter()
        .any(|tool| tool["name"] == "endpoints_list");
    assert!(
        lists_router_tool,
        "the session endpoint's own tools: {listed}"
    );
    // Assert: no listed pattern keeps a form RE2 rejects (the live agy 1.5.20 failure).
    let mut patterns = Vec::new();
    collect_patterns(&listed, &mut patterns);
    assert!(!patterns.is_empty(), "the Router's schemas carry patterns");
    for pattern in &patterns {
        assert!(
            !pattern.contains("\\u") && !pattern.contains("(?!") && !pattern.contains("(?="),
            "RE2 rejects {pattern:?}"
        );
    }
    stopped.expect("Host shutdown");
}

/// Oracle: D84 and the commission's scope — a call to a Router-injected MCP
/// server's tool is allowed once by the Router itself, in Antigravity's
/// default asking mode, without a person.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_router_tool_permission_is_allowed_once_without_a_person() {
    // Arrange
    let mut host = AcpBusyHost::start(&BusyAgent::Antigravity).await;

    // Act
    host.send_prompt(3, "call router tool").await;
    let answered = host.response(3).await;
    let frames = agent_frame_list(&host.receipt);
    let asked_a_person = host.hub_events().await.iter().any(|record| {
        record["event"]["kind"] == "interactionRequested"
            || record.to_string().contains("interactionRequested")
    });
    let stopped = host.shutdown().await;

    // Assert
    let permission_answer = frames
        .iter()
        .find(|frame| frame.get("method").is_none() && frame["id"] == "permission-1")
        .unwrap_or_else(|| panic!("the Router answered the permission request: {frames:?}"));
    assert_eq!(
        permission_answer["result"]["outcome"],
        json!({"outcome":"selected","optionId":"allow"}),
        "{permission_answer}"
    );
    assert_eq!(answered["result"]["stopReason"], "end_turn", "{answered}");
    assert!(!asked_a_person, "no person is asked for a Router tool");
    stopped.expect("Host shutdown");
}

/// Oracle: the commission's scope — "never wildcard-allowing arbitrary
/// third-party MCP servers". A call to another server's tool is not allowed
/// by the Router on its own: it takes the ordinary approval path, which with
/// no person attached to this session answers it cancelled, so nothing runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_servers_tool_permission_is_not_allowed_by_the_router() {
    // Arrange
    let mut host = AcpBusyHost::start(&BusyAgent::Antigravity).await;

    // Act
    host.send_prompt(3, "call other tool").await;
    let answered = host.response(3).await;
    let frames = agent_frame_list(&host.receipt);
    let stopped = host.shutdown().await;

    // Assert
    let permission_answer = frames
        .iter()
        .find(|frame| frame.get("method").is_none() && frame["id"] == "permission-1")
        .unwrap_or_else(|| panic!("the permission request was answered: {frames:?}"));
    assert_eq!(
        permission_answer["result"]["outcome"],
        json!({"outcome":"cancelled"}),
        "another server's tool is never allowed by the Router itself: {permission_answer}"
    );
    assert_eq!(answered["result"]["stopReason"], "end_turn", "{answered}");
    stopped.expect("Host shutdown");
}

/// Every `pattern` keyword's value in a JSON document, at any depth.
fn collect_patterns(value: &Value, patterns: &mut Vec<String>) {
    match value {
        Value::Object(object) => {
            if let Some(Value::String(pattern)) = object.get("pattern") {
                patterns.push(pattern.clone());
            }
            object
                .values()
                .for_each(|child| collect_patterns(child, patterns));
        }
        Value::Array(items) => items
            .iter()
            .for_each(|child| collect_patterns(child, patterns)),
        _ => {}
    }
}
