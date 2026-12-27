//! The collaboration API through the real axum app on both listeners: localhost TCP and a
//! Unix socket. Public calls are stateless; metadata uses one fixture machine session.
use crate::api_test_harness::{
    ServedApi, TEST_PROTOCOL_VERSION, TEST_SERVICE_ID, api_config, test_identity,
};
use crate::request_slot_holder::RequestSlotHolder;
use collaboration_protocol::McpEndpoint;
use reqwest::header::{ACCEPT, CONTENT_TYPE, ORIGIN};
use serde_json::{Value, json};
use std::time::Duration;

fn private_directory() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt as _;
    // Unix socket paths are short; the system temporary directory can exceed the limit.
    let directory = tempfile::tempdir_in("/tmp").expect("private test directory");
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private directory permissions");
    directory
}

fn structured(result: &rmcp::model::CallToolResult) -> Value {
    result
        .structured_content
        .clone()
        .expect("structured tool result")
}

#[tokio::test]
async fn arguments_that_do_not_decode_get_a_structured_validation_failure_on_both_listeners() {
    // Arrange: tools whose arguments rmcp decodes before the handler runs.
    let directory = private_directory();
    let config = api_config(test_identity().build(), directory.path());
    let tcp = ServedApi::tcp(&config).await;
    let unix = ServedApi::unix(&config, &directory.path().join("api.sock"));
    let target = json!({
        "endpoint": {"serviceId": TEST_SERVICE_ID, "endpointId": "codex-local"},
        "sessionId": "rename-target"
    });
    let malformed = [
        ("session_rename", json!({"target": target, "name": null})),
        ("session_rename", json!({"target": target})),
        ("events_observe", json!({})),
    ];

    for api in [&tcp, &unix] {
        for (tool, arguments) in &malformed {
            // Act
            let answer = api.call_tool(tool, arguments.clone()).await;

            // Assert: a typed refusal before dispatch, not text a client cannot read.
            assert_eq!(answer.is_error, Some(true), "{tool}: {answer:?}");
            let failure = answer
                .structured_content
                .unwrap_or_else(|| panic!("{tool} answered without structured content"));
            assert_eq!(failure["kind"], "protocolViolation", "{tool}: {failure}");
            assert_eq!(failure["stage"], "validation", "{tool}: {failure}");
            assert_eq!(failure["effect"], "none", "{tool}: {failure}");
            assert!(
                failure["message"]
                    .as_str()
                    .is_some_and(|text| !text.is_empty()),
                "{tool}: {failure}"
            );
        }
    }
    tcp.stop().await;
    unix.stop().await;
}

#[tokio::test]
async fn a_listener_past_its_request_limit_answers_overloaded() {
    // Arrange: the only slot is held by a call that ends when the holder releases it.
    let directory = private_directory();
    let (identity, holder) =
        RequestSlotHolder::install(test_identity(), TEST_SERVICE_ID, directory.path())
            .await
            .expect("slot holder");
    let mut config = api_config(identity.build(), directory.path());
    config.concurrent_requests = 1;
    let api = ServedApi::tcp(&config).await;
    // Raw stateless calls: an rmcp client's handshake would itself take the only slot.
    let url = api.url(McpEndpoint::Session);
    let hold = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
        "name": RequestSlotHolder::TOOL, "arguments": holder.arguments()
    }});
    let holding = tokio::spawn(async move {
        reqwest::Client::new()
            .post(url)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .header("mcp-protocol-version", TEST_PROTOCOL_VERSION)
            .json(&hold)
            .send()
            .await
            .expect("holding call")
            .status()
    });
    api.await_active_calls(1, Duration::from_secs(5)).await;

    // Act
    let (status, shed) = api
        .post(
            &json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{
                "name":"endpoints_list","arguments":{}
            }}),
        )
        .await;

    // Assert
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(shed["id"], 7);
    assert_eq!(shed["result"]["isError"], true);
    assert_eq!(shed["result"]["structuredContent"]["kind"], "overloaded");
    assert_eq!(shed["result"]["structuredContent"]["effect"], "none");
    let (_, other_endpoint) = api
        .post(
            &json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{
                "name":"message_inbox","arguments":{}
            }}),
        )
        .await;
    assert_eq!(
        other_endpoint["result"]["structuredContent"]["kind"], "overloaded",
        "the three endpoints share the listener's one request limit"
    );
    holder.release().await.expect("release the slot");
    assert!(holding.await.expect("holding call join").is_success());
    let (_, admitted) = api
        .post(
            &json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{
                "name":"endpoints_list","arguments":{}
            }}),
        )
        .await;
    assert_ne!(
        admitted["result"]["structuredContent"]["kind"], "overloaded",
        "capacity returns once the holding call ends"
    );
    api.stop().await;
}

#[path = "collaboration_api_router_tests/call_lifecycle.rs"]
mod call_lifecycle;

#[path = "collaboration_api_router_tests/endpoint_routing.rs"]
mod endpoint_routing;

#[path = "collaboration_api_router_tests/keep_warm_toggle_tcp.rs"]
mod keep_warm_toggle_tcp;

#[path = "collaboration_api_router_tests/stdio_discovery.rs"]
mod stdio_discovery;

#[tokio::test]
async fn a_foreign_browser_origin_is_refused_before_dispatch() {
    // Arrange: the default listener, with no proxy authority configured.
    let directory = private_directory();
    let config = api_config(test_identity().build(), directory.path());
    let api = ServedApi::tcp(&config).await;

    // Act
    let response = reqwest::Client::new()
        .post(api.url(McpEndpoint::Session))
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header(ORIGIN, "https://invalid.example")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))
        .send()
        .await
        .expect("origin response");

    // Assert
    assert_eq!(response.status(), reqwest::StatusCode::FORBIDDEN);
    api.stop().await;
}

#[tokio::test]
async fn the_api_serves_on_ipv6_loopback() {
    // Arrange
    let directory = private_directory();
    let config = api_config(test_identity().build(), directory.path());
    let api = ServedApi::tcp_at(&config, "[::1]:0").await;

    // Act
    let (status, listed) = api
        .post_to(
            McpEndpoint::Session,
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
        )
        .await;

    // Assert
    assert!(status.is_success());
    assert!(
        listed["result"]["tools"]
            .as_array()
            .is_some_and(|tools| !tools.is_empty())
    );
    api.stop().await;
}

#[tokio::test]
async fn the_same_call_returns_the_same_structured_result_on_tcp_and_unix() {
    // Arrange: one installation read on a still application clock.
    let directory = private_directory();
    let application = test_identity()
        .with_installation_peer(
            collaboration_protocol::InstallationPeerId::try_from(uuid::Uuid::now_v7().to_string())
                .expect("installation peer"),
        )
        .expect("installation peer")
        .build();
    let config = api_config(application, directory.path());
    let tcp = ServedApi::tcp(&config).await;
    let unix = ServedApi::unix(&config, &directory.path().join("api.sock"));

    // Act
    let over_tcp = tcp.call_tool("installation_show", json!({})).await;
    let over_unix = unix.call_tool("installation_show", json!({})).await;
    let tcp_tools = tcp
        .client(McpEndpoint::Session)
        .await
        .list_all_tools()
        .await
        .expect("TCP tools");
    let unix_tools = unix
        .client(McpEndpoint::Session)
        .await
        .list_all_tools()
        .await
        .expect("Unix tools");

    // Assert
    assert_eq!(over_tcp.is_error, Some(false), "{over_tcp:?}");
    assert_eq!(structured(&over_tcp), structured(&over_unix));
    assert_eq!(structured(&over_tcp)["serviceId"], TEST_SERVICE_ID);
    assert_eq!(tcp_tools, unix_tools, "both listeners offer the same tools");
    tcp.stop().await;
    unix.stop().await;
}

#[tokio::test]
async fn schema_required_fields_reach_each_tool_without_missing_field_errors() {
    // Arrange: no stores behind the tools; each call only has to decode.
    let directory = private_directory();
    let config = api_config(test_identity().build(), directory.path());
    let api = ServedApi::tcp(&config).await;
    let mut tools = Vec::new();
    for endpoint in McpEndpoint::WITH_ROUTER_TOOLS {
        let (_, listed) = api
            .post_to(
                endpoint,
                &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
            )
            .await;
        tools.extend(
            listed["result"]["tools"]
                .as_array()
                .expect("advertised tools")
                .clone(),
        );
    }

    for (index, tool) in tools.iter().enumerate() {
        let name = tool["name"].as_str().expect("tool name");
        let schema = &tool["inputSchema"];
        let arguments = schema_required_object(schema, &schema["$defs"]);

        // Act
        let (_, response) = api
            .post(&json!({
                "jsonrpc":"2.0","id":index + 2,"method":"tools/call",
                "params":{"name":name,"arguments":arguments}
            }))
            .await;

        // Assert
        let encoded = response.to_string();
        assert!(
            !encoded.contains("missing field") && !encoded.contains("requires "),
            "{name} rejected the schema-required input as incomplete: {encoded}"
        );
    }
    api.stop().await;
}

fn schema_required_object(schema: &Value, definitions: &Value) -> Value {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let name = reference.strip_prefix("#/$defs/").unwrap_or_default();
        return schema_required_object(&definitions[name], definitions);
    }
    if let Some(constant) = schema.get("const") {
        return constant.clone();
    }
    if let Some(variants) = schema.get("enum").and_then(Value::as_array) {
        return variants.first().cloned().unwrap_or(Value::Null);
    }
    for keyword in ["oneOf", "anyOf"] {
        if let Some(variants) = schema.get(keyword).and_then(Value::as_array) {
            return variants
                .first()
                .map(|variant| schema_required_object(variant, definitions))
                .unwrap_or(Value::Null);
        }
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("object") => {
            let required = schema["required"].as_array().cloned().unwrap_or_default();
            let mut object = serde_json::Map::new();
            for field in required.iter().filter_map(Value::as_str) {
                object.insert(
                    field.to_owned(),
                    schema_required_object(&schema["properties"][field], definitions),
                );
            }
            Value::Object(object)
        }
        Some("array") => Value::Array(Vec::new()),
        Some("integer" | "number") => schema.get("minimum").cloned().unwrap_or(json!(1)),
        Some("boolean") => Value::Bool(false),
        Some("string") => {
            if schema.get("format").and_then(Value::as_str) == Some("date-time") {
                json!("2026-09-24T00:00:00Z")
            } else if schema
                .get("pattern")
                .and_then(Value::as_str)
                .is_some_and(|pattern| pattern.contains("7[0-9a-f]{3}"))
            {
                json!("019f0000-0000-7000-8000-000000000001")
            } else if schema
                .get("pattern")
                .and_then(Value::as_str)
                .is_some_and(|pattern| pattern.contains("[a-z]"))
            {
                json!("fixture")
            } else if schema.get("minLength").and_then(Value::as_u64).unwrap_or(0) > 0 {
                json!("x")
            } else {
                json!("")
            }
        }
        _ => Value::Null,
    }
}

#[tokio::test]
async fn keep_warm_tools_require_owner_only_unix_socket_and_reject_tcp() {
    let directory = private_directory();
    let config = api_config(test_identity().build(), directory.path());
    let tcp = ServedApi::tcp(&config).await;
    let unix = ServedApi::unix(&config, &directory.path().join("api.sock"));
    let session_id = "019f0000-0000-7000-8000-000000000001";
    let calls = [
        (
            "keep_warm_set",
            json!({
                "callerSessionId": "fixture-caller",
                "scope": {"kind": "org"},
                "harness": "claude",
                "policy": {"kind": "disabled"}
            }),
        ),
        (
            "keep_warm_clear",
            json!({
                "callerSessionId": "fixture-caller",
                "scope": {"kind": "org"},
                "harness": "claude"
            }),
        ),
        (
            "keep_warm_list",
            json!({"callerSessionId": "fixture-caller"}),
        ),
        (
            "keep_warm_effective",
            json!({
                "callerSessionId": "fixture-caller",
                "sessionId": session_id
            }),
        ),
    ];

    for (tool, arguments) in calls {
        let tcp_reply = tcp.call_tool(tool, arguments.clone()).await;
        assert_eq!(tcp_reply.is_error, Some(true), "{tool} must fail on TCP");
        assert_eq!(
            structured(&tcp_reply),
            json!({"kind": "refused", "value": {"kind": "ownerSocketRequired"}}),
            "{tool} must refuse TCP callers with ownerSocketRequired"
        );

        let unix_reply = unix.call_tool(tool, arguments).await;
        assert_ne!(
            structured(&unix_reply)["value"]["kind"],
            json!("ownerSocketRequired"),
            "{tool} on owner-only Unix socket must pass the owner-socket gate"
        );
    }

    // A session's own toggle is not owner-socket-only; its successful TCP
    // dispatch is proven in `keep_warm_toggle_tcp`.

    tcp.stop().await;
    unix.stop().await;
}

/// It names the sockets of the owner's Codex accounts. An agent reaches the Router over TCP.
#[tokio::test]
async fn where_a_codex_session_runs_is_not_said_to_agents_nor_listed() {
    let directory = private_directory();
    let config = api_config(test_identity().build(), directory.path());
    let request = json!({"sessionId":"some-session","purpose":"observe"});

    let agents = ServedApi::tcp(&config).await;
    let refused = agents.call_tool("codex_session_server", request).await;
    assert_eq!(refused.is_error, Some(true));
    assert!(structured(&refused).to_string().contains("owner socket"));
    // The accounts' folders come with what the owner calls the accounts.
    let refused = agents.call_tool("codex_account_folders", json!({})).await;
    assert_eq!(refused.is_error, Some(true));
    assert!(structured(&refused).to_string().contains("owner socket"));
    let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}});
    let (_, listed) = agents.post_to(McpEndpoint::Session, &list).await;
    for tool in ["codex_session_server", "codex_account_folders"] {
        assert!(!listed.to_string().contains(tool), "{tool}");
    }
    // How a Router says that it does not know a call. Clients take it for an older Router.
    let unknown = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"no_such_tool","arguments":{}}});
    let (_, unknown) = agents.post_to(McpEndpoint::Session, &unknown).await;
    let error = &unknown["error"];
    assert_eq!(
        (&error["code"], error.get("data")),
        (&json!(-32602), None),
        "{unknown}"
    );
    agents.stop().await;
}
