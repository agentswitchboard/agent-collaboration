//! The Router's own tools inside Antigravity (DEL-12 Slice 3, D84). Antigravity
//! advertises no HTTP MCP and runs client-supplied stdio MCP servers, so each
//! session carries the Router's three MCP servers as the stdio bridge command
//! with that server's real HTTP URL. Calls to those servers' tools are allowed
//! once without a person; nothing else is.

use super::acp_busy_host::{ANTIGRAVITY_BRIDGE, AcpBusyHost, BusyAgent, agent_frame_list};
use collaboration_client::mcp_stdio_bridge::{
    RouterMcpEndpointUrl, ToolSchemaPatterns, run_mcp_stdio_bridge,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, duplex};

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

/// Oracle: D84 and real-session step 8. Every Router server arrives as one
/// stdio entry running the bridge with `--url` set to that server's endpoint.
/// Run against that URL, the bridge reaches the Host's live MCP endpoint: it
/// initializes and lists the Router's tools.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_sessions_carry_the_router_mcp_servers_over_the_stdio_bridge() {
    // Arrange
    let host = AcpBusyHost::start(&BusyAgent::Antigravity).await;
    let servers = session_mcp_servers(&agent_frame_list(&host.receipt));
    let channels = host.published_capabilities("antigravity-local").await;

    // Assert: the endpoint says the Router's MCP reaches it, by the Router's bridge.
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
        json!({"name":"collaborationMcp","status":"supported","evidence":"routerQualified"}),
        "{channels}"
    );

    // Assert: the three Router servers, each as the bridge with its URL.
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
        "{servers:?}"
    );
    for server in &servers {
        assert_eq!(server["command"], ANTIGRAVITY_BRIDGE, "{server}");
        assert!(
            server.get("type").is_none() || server["type"] == "stdio",
            "{server}"
        );
        let args = server["args"].as_array().expect("bridge arguments");
        assert_eq!(
            args[..3],
            [
                json!("mcp-stdio-bridge"),
                json!("--re2-schema-patterns"),
                json!("--url")
            ],
            "{server}"
        );
    }
    let session_url = servers[0]["args"][3]
        .as_str()
        .expect("session URL")
        .to_owned();
    assert!(session_url.ends_with("/mcp/session"), "{session_url}");

    // Act: run the bridge against that URL as Antigravity would.
    let endpoint = RouterMcpEndpointUrl::parse(&session_url).expect("a loopback endpoint");
    // The bridge's client needs the TLS provider its `codex-router` entry installs first.
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
    let (mut client_input, bridge_input) = duplex(1 << 20);
    let (bridge_output, client_output) = duplex(1 << 22);
    let bridge = tokio::spawn(run_mcp_stdio_bridge(
        endpoint,
        ToolSchemaPatterns::Re2,
        std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
        bridge_input,
        bridge_output,
    ));
    let mut replies = BufReader::new(client_output).lines();
    for message in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-11-25","capabilities":{},
            "clientInfo":{"name":"antigravity-client","version":"v1.0.0"}}}),
    ] {
        client_input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .expect("write");
    }
    let initialized: Value =
        serde_json::from_str(&replies.next_line().await.expect("read").expect("reply"))
            .expect("json");
    for message in [
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    ] {
        client_input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .expect("write");
    }
    let listed: Value =
        serde_json::from_str(&replies.next_line().await.expect("read").expect("reply"))
            .expect("json");
    drop(client_input);
    bridge
        .await
        .expect("bridge task")
        .expect("bridge ends cleanly");
    let stopped = host.shutdown().await;

    // Assert: the live endpoint answered through the bridge.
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

/// The person's rules in their own Antigravity settings, as they are when the tool is called.
/// A tool that they deny, and every tool when the settings cannot be read, is theirs to
/// answer; with nobody there it is cancelled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_router_tool_that_the_person_denies_is_not_allowed_by_the_router() {
    let denied = r#"{"permissions": {"deny": ["mcp(agent-router-session/*)"]}}"#;
    let other = r#"{"permissions": {"deny": ["mcp(agent-router-workspace/*)"]}}"#;
    for (settings, expected) in [
        (denied, json!({"outcome": "cancelled"})),
        ("{ not json", json!({"outcome": "cancelled"})),
        (other, json!({"outcome": "selected", "optionId": "allow"})),
    ] {
        // Arrange: the person writes the rule while the program runs.
        let home = tempfile::tempdir().expect("a home");
        let mut host = AcpBusyHost::start(&BusyAgent::AntigravityOf(home.path())).await;
        let folder = home.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&folder).expect("settings folder");
        std::fs::write(folder.join("settings.json"), settings).expect("settings");

        // Act
        host.send_prompt(3, "call router tool").await;
        host.response(3).await;
        let frames = agent_frame_list(&host.receipt);
        host.shutdown().await.expect("Host shutdown");

        // Assert
        let answer = frames
            .iter()
            .find(|frame| frame.get("method").is_none() && frame["id"] == "permission-1")
            .unwrap_or_else(|| panic!("the permission request was answered: {frames:?}"));
        assert_eq!(answer["result"]["outcome"], expected, "{settings}");
    }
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
