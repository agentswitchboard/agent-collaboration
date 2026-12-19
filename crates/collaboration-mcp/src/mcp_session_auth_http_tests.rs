//! Loopback HTTP MCP Hop 1 bearer authentication and caller anti-spoof tests.

use std::sync::Arc;
use std::time::Duration;

use collaboration_protocol::{
    EndpointId, EndpointRef, McpEndpoint, OperationId, SessionId, SessionRef, UuidIdentity,
};
use collaboration_service::{PendingSessionMcpToken, SessionMcpTokenRegistry};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::api_test_harness::{
    ServedApi, TEST_PROTOCOL_VERSION, TEST_SERVICE_ID, api_config, test_identity,
};

#[path = "pending_http_call_lifecycle_test.rs"]
mod pending_call_lifecycle;

fn test_endpoint() -> EndpointRef {
    EndpointRef {
        service_id: UuidIdentity::try_from(TEST_SERVICE_ID.to_owned()).expect("service uuid"),
        endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint id"),
    }
}

fn test_session(id: &str) -> SessionRef {
    SessionRef {
        endpoint: test_endpoint(),
        session_id: SessionId::try_from(id.to_owned()).expect("session id"),
    }
}

async fn post_mcp(url: &str, auth_header: Option<&str>, body: Value) -> (StatusCode, Value) {
    let mut request = reqwest::Client::new()
        .post(url)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header("mcp-protocol-version", TEST_PROTOCOL_VERSION)
        .json(&body);
    if let Some(auth) = auth_header {
        request = request.header(AUTHORIZATION, auth);
    }
    let response = request.send().await.expect("http post");
    let status = response.status();
    let text = response.text().await.expect("response body");
    let parsed = serde_json::from_str(&text).unwrap_or_else(|_| Value::String(text));
    (status, parsed)
}

fn tool_call(id: u64, name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments }
    })
}

#[tokio::test]
async fn codex_create_tools_refuse_unproven_callers_and_missing_lifecycle() {
    let directory = tempfile::tempdir().unwrap();
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let parent = test_session("codex-parent");
    let bearer = registry.mint_bound(parent.clone(), None).unwrap();
    let auth = format!("Bearer {}", bearer.bearer_token());
    let endpoint = json!({"serviceId":TEST_SERVICE_ID,"endpointId":"codex-local"});
    let description = serde_json::from_value(json!({
        "endpoint":endpoint,"label":"Codex auth fixture",
        "availability":{"state":"available","observedAt":"2026-09-19T00:00:00Z"},
        "channels":[{"kind":"acp","transport":"unixJsonLines","path":"absent.sock",
            "schemaDigest":format!("sha256:{}", collaboration_protocol::ACP_SCHEMA_DIGEST)}]
    }))
    .unwrap();
    let application = test_identity()
        .with_endpoints(vec![description])
        .unwrap()
        .build();
    let mut config = api_config(application, directory.path());
    config.mcp_token_authenticator = Some(registry);
    let api = ServedApi::tcp(&config).await;
    let url = api.url(McpEndpoint::Session);
    let create = json!({
        "operationId":OperationId::generate(), "endpoint":endpoint,
        "workingDirectory":directory.path(), "access":"workspace-write",
        "createdBy":parent,"model":"gpt-5.6-sol","effort":"low"
    });
    let tools = [
        ("conversation_create", create.clone()),
        (
            "conversation_create_and_prompt",
            json!({
                "create":create,"message":{"kind":"agent","sender":parent,"text":"first input"}
            }),
        ),
    ];
    for (name, arguments) in tools {
        for (authorization, expected) in [
            (None, "authenticationRequired"),
            (Some(auth.as_str()), "unavailable"),
        ] {
            let (status, body) =
                post_mcp(&url, authorization, tool_call(1, name, arguments.clone())).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["result"]["isError"], true);
            let error = &body["result"]["structuredContent"];
            assert_eq!(error["kind"], expected, "{body}");
            assert_eq!(error["effect"], "none");
            if authorization.is_some() {
                assert_eq!(error["stage"], "admission");
                assert!(
                    error["message"]
                        .as_str()
                        .unwrap()
                        .contains("Central session start admission is not configured on this Host")
                );
            }
        }
    }
    api.stop().await;
}

/// Serves the API with a registry holding one token minted for a creation that has not
/// settled.
async fn served_with_pending_token(
    shutdown_grace: Option<Duration>,
) -> (
    tempfile::TempDir,
    Arc<SessionMcpTokenRegistry>,
    ServedApi,
    PendingSessionMcpToken,
) {
    let directory = tempfile::tempdir().expect("tempdir");
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let mut config = api_config(test_identity().build(), directory.path());
    config.mcp_token_authenticator = Some(Arc::clone(&registry) as _);
    let api = match shutdown_grace {
        Some(grace) => ServedApi::tcp_with_call_grace(&config, grace).await,
        None => ServedApi::tcp(&config).await,
    };
    let pending = registry
        .mint_pending(test_endpoint(), OperationId::generate(), None)
        .expect("mint pending");
    (directory, registry, api, pending)
}

fn spawn_post(url: String, token: &str, body: Value) -> JoinHandle<(StatusCode, Value)> {
    let auth = format!("Bearer {token}");
    tokio::spawn(async move { post_mcp(&url, Some(&auth), body).await })
}

/// Yields until `waiters` requests are held waiting on `pending`'s bind. No clock: the
/// budget bounds the yields, not time.
async fn until_requests_wait(
    registry: &SessionMcpTokenRegistry,
    pending: &PendingSessionMcpToken,
    waiters: usize,
) {
    for _ in 0..100_000 {
        if registry.pending_bind_waiters(&pending.handle()) == waiters {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("{waiters} requests never reached the pending-bind wait");
}

#[tokio::test]
async fn a_pending_token_s_request_waits_for_the_bind_then_runs_as_the_bound_session() {
    // Arrange
    let (_directory, registry, api, pending) = served_with_pending_token(None).await;
    let session = test_session("session-bound-after-wait");
    let token = pending.bearer_token().to_owned();
    let listed = spawn_post(
        api.url(McpEndpoint::Session),
        &token,
        tool_call(1, "endpoints_list", json!({})),
    );
    let spoofed = spawn_post(
        api.url(McpEndpoint::Coordination),
        &token,
        tool_call(
            2,
            "message_inbox",
            json!({ "callerSessionId": "session-victim" }),
        ),
    );
    let own = spawn_post(
        api.url(McpEndpoint::Coordination),
        &token,
        tool_call(
            3,
            "message_inbox",
            json!({ "callerSessionId": "session-bound-after-wait" }),
        ),
    );
    until_requests_wait(&registry, &pending, 3).await;
    tokio::task::yield_now().await;
    assert!(
        !listed.is_finished() && !spoofed.is_finished() && !own.is_finished(),
        "no request may be answered before its token is bound"
    );

    // Act
    assert!(registry.bind_pending(&pending.handle(), session));

    // Assert
    let (status, body) = listed.await.expect("listed request");
    assert_eq!(status, StatusCode::OK, "bound token must succeed: {body}");
    assert_eq!(body["result"]["isError"], json!(false));
    // Attributed to the bound session: another session's id is a caller mismatch, its own is
    // not, and neither is treated as bearerless.
    let (status, body) = spoofed.await.expect("spoofed request");
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["result"]["structuredContent"]["kind"],
        json!("callerMismatch"),
        "{body}"
    );
    let (status, body) = own.await.expect("own request");
    assert_eq!(status, StatusCode::OK);
    let kind = &body["result"]["structuredContent"]["kind"];
    assert_ne!(kind, &json!("callerMismatch"), "{body}");
    assert_ne!(kind, &json!("authenticationRequired"), "{body}");

    api.stop().await;
}

#[tokio::test]
async fn an_in_flight_tool_call_is_refused_when_creation_revokes_the_pending_token() {
    // Arrange
    let (_directory, registry, api, pending) = served_with_pending_token(None).await;
    let request = spawn_post(
        api.url(McpEndpoint::Session),
        pending.bearer_token(),
        tool_call(1, "endpoints_list", json!({})),
    );
    until_requests_wait(&registry, &pending, 1).await;

    // Act
    registry.revoke_pending(&pending.handle());

    // Assert
    let (status, body) = request.await.expect("request");
    assert_pending_rejection(status, &body);

    api.stop().await;
}

#[tokio::test]
async fn an_in_flight_tool_call_is_refused_when_the_registry_revokes_all_tokens() {
    // Arrange
    let (_directory, registry, api, pending) = served_with_pending_token(None).await;
    let request = spawn_post(
        api.url(McpEndpoint::Session),
        pending.bearer_token(),
        tool_call(1, "endpoints_list", json!({})),
    );
    until_requests_wait(&registry, &pending, 1).await;

    // Act
    registry.revoke_all();

    // Assert
    let (status, body) = request.await.expect("request");
    assert_pending_rejection(status, &body);

    api.stop().await;
}

fn assert_pending_rejection(status: StatusCode, body: &Value) {
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["isError"], true, "{body}");
    let detail = &body["result"]["structuredContent"];
    assert_eq!(detail["kind"], "authenticationRequired", "{body}");
    assert_eq!(detail["stage"], "authentication", "{body}");
    assert_eq!(detail["effect"], "none", "{body}");
}

#[tokio::test]
async fn invalid_non_bearer_duplicate_and_revoked_tokens_return_401_unauthorized() {
    let directory = tempfile::tempdir().expect("tempdir");
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let mut config = api_config(test_identity().build(), directory.path());
    config.mcp_token_authenticator = Some(Arc::clone(&registry) as _);
    let api = ServedApi::tcp(&config).await;
    let url = api.url(McpEndpoint::Session);
    let call = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "endpoints_list", "arguments": {} }
    });
    let pending = registry
        .mint_pending(
            test_endpoint(),
            OperationId::try_from("01960000-0000-7000-8000-000000000001".to_owned()).expect("op"),
            None,
        )
        .expect("mint pending");
    let token = pending.bearer_token().to_owned();

    // Invalid bearer token and non-Bearer scheme both fail closed with 401.
    let (status, _) = post_mcp(&url, Some("Bearer sb_mcp_invalid"), call.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = post_mcp(&url, Some("Basic dXNlcjpwYXNz"), call.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Once bound, the token authenticates cleanly.
    let session = test_session("session-bound-1");
    assert!(registry.bind_pending(&pending.handle(), session.clone()));
    let (status, body) = post_mcp(&url, Some(&format!("Bearer {token}")), call.clone()).await;
    assert_eq!(status, StatusCode::OK, "bound token must succeed: {body}");
    assert_eq!(body["result"]["isError"], json!(false));

    // Duplicate Authorization headers must fail closed with 401 even when one carries a valid token.
    let mut dup_headers = reqwest::header::HeaderMap::new();
    dup_headers.append(
        reqwest::header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("header"),
    );
    dup_headers.append(
        reqwest::header::AUTHORIZATION,
        "Bearer sb_mcp_second".parse().expect("header"),
    );
    let dup_response = reqwest::Client::new()
        .post(&url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(
            reqwest::header::ACCEPT,
            "application/json, text/event-stream",
        )
        .header("mcp-protocol-version", "2025-06-18")
        .headers(dup_headers)
        .json(&call)
        .send()
        .await
        .expect("send duplicate auth request");
    assert_eq!(
        dup_response.status(),
        StatusCode::UNAUTHORIZED,
        "duplicate Authorization headers must fail closed with 401"
    );

    // After revocation, the same token returns 401 immediately.
    registry.revoke_session(&session);
    let revoked_auth = format!("Bearer {token}");
    for request in [
        call,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "initialize",
            "params": {
                "protocolVersion": TEST_PROTOCOL_VERSION,
                "clientInfo": {"name": "provider-preload", "version": "1"},
                "capabilities": {}
            }
        }),
    ] {
        for auth in ["Bearer sb_mcp_invalid", revoked_auth.as_str()] {
            let (status, _) = post_mcp(&url, Some(auth), request.clone()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{}", request["method"]);
        }
    }

    api.stop().await;
}

#[tokio::test]
async fn bound_session_rejects_spoofed_caller_session_id_on_coordination_and_workspace_tools() {
    let directory = tempfile::tempdir().expect("tempdir");
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let bound = registry
        .mint_bound(test_session("session-owner"), None)
        .expect("mint bound");
    let auth = format!("Bearer {}", bound.bearer_token());
    let mut config = api_config(test_identity().build(), directory.path());
    config.mcp_token_authenticator = Some(Arc::clone(&registry) as _);
    let api = ServedApi::tcp(&config).await;

    // Coordination endpoint: spoofed callerSessionId is refused before tool execution.
    let coord_url = api.url(McpEndpoint::Coordination);
    let spoof_coord = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "message_inbox",
            "arguments": { "callerSessionId": "session-victim" }
        }
    });
    let (status, body) = post_mcp(&coord_url, Some(&auth), spoof_coord).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["result"]["isError"], json!(true));
    assert_eq!(
        body["result"]["structuredContent"]["kind"],
        json!("callerMismatch")
    );

    // Workspace endpoint: spoofed callerSessionId is also refused before tool execution.
    let ws_url = api.url(McpEndpoint::Workspace);
    let spoof_ws = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "workspace_list",
            "arguments": {
                "callerSessionId": "session-victim",
                "cursor": { "order": "newestFirst" },
                "limit": 10
            }
        }
    });
    let (status, body) = post_mcp(&ws_url, Some(&auth), spoof_ws).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["result"]["isError"], json!(true));
    assert_eq!(
        body["result"]["structuredContent"]["kind"],
        json!("callerMismatch")
    );

    // Omitting callerSessionId injects the bound session ID (never triggers callerMismatch).
    let omitted = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "message_inbox",
            "arguments": {}
        }
    });
    let (status, body) = post_mcp(&coord_url, Some(&auth), omitted).await;
    assert_eq!(status, StatusCode::OK);
    assert_ne!(
        body["result"]["structuredContent"]["kind"],
        json!("callerMismatch")
    );

    // L1: Authenticated Hop 1 bearer caller sending keep_warm_set over Model TCP (even with
    // mismatched callerSessionId) must receive ownerSocketRequired, NOT callerMismatch.
    let keep_warm_tcp = json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "keep_warm_set",
            "arguments": {
                "callerSessionId": "session-victim",
                "scope": { "kind": "org" },
                "harness": "cursor",
                "policy": { "kind": "enabled", "everyMinutes": 4, "forHours": 2 }
            }
        }
    });
    let (status, body) = post_mcp(&coord_url, Some(&auth), keep_warm_tcp).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["result"]["isError"], json!(true));
    assert_eq!(
        body["result"]["structuredContent"],
        json!({"kind": "refused", "value": {"kind": "ownerSocketRequired"}}),
        "authenticated Model TCP keep_warm_set must refuse with ownerSocketRequired first: {body}"
    );

    api.stop().await;
}

#[tokio::test]
async fn bearerless_http_call_cannot_impersonate_hop1_bound_session_on_coordination_or_workspace() {
    let directory = tempfile::tempdir().expect("tempdir");
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let _bound = registry
        .mint_bound(test_session("session-protected"), None)
        .expect("mint bound");
    let mut config = api_config(test_identity().build(), directory.path());
    config.mcp_token_authenticator = Some(Arc::clone(&registry) as _);
    let api = ServedApi::tcp(&config).await;

    // Bearerless call to /mcp/coordination claiming a Hop-1-bound session's callerSessionId -> refused!
    let coord_url = api.url(McpEndpoint::Coordination);
    let impersonate_coord = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "message_inbox",
            "arguments": { "callerSessionId": "session-protected" }
        }
    });
    let (status, body) = post_mcp(&coord_url, None, impersonate_coord).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["result"]["isError"], json!(true));
    assert_eq!(
        body["result"]["structuredContent"]["kind"],
        json!("authenticationRequired"),
        "bearerless coordination call must not impersonate a Hop-1-bound session: {body}"
    );
    let detail = &body["result"]["structuredContent"];
    assert_eq!(detail["stage"], "authentication");
    assert_eq!(detail["effect"], "none");
    let guidance = detail["message"].as_str().unwrap();
    assert!(guidance.starts_with("session requires a Hop 1 bearer token"));
    assert!(guidance.contains("equivalent agent-collaboration CLI command in this same chat"));
    assert!(guidance.ends_with("Never paste the token."));

    // Bearerless call to /mcp/workspace claiming a Hop-1-bound session's callerSessionId -> refused!
    let ws_url = api.url(McpEndpoint::Workspace);
    let impersonate_ws = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "workspace_list",
            "arguments": {
                "callerSessionId": "session-protected",
                "cursor": { "order": "newestFirst" },
                "limit": 10
            }
        }
    });
    let (status, body) = post_mcp(&ws_url, None, impersonate_ws).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["result"]["isError"], json!(true));
    assert_eq!(
        body["result"]["structuredContent"]["kind"],
        json!("authenticationRequired"),
        "bearerless workspace call must not impersonate a Hop-1-bound session: {body}"
    );
    let detail = &body["result"]["structuredContent"];
    assert_eq!(detail["stage"], "authentication");
    assert_eq!(detail["effect"], "none");
    let guidance = detail["message"].as_str().unwrap();
    assert!(guidance.starts_with("session requires a Hop 1 bearer token"));
    assert!(guidance.contains("equivalent agent-collaboration CLI command in this same chat"));
    assert!(guidance.ends_with("Never paste the token."));

    api.stop().await;
}

#[tokio::test]
async fn settings_tools_enforce_hop1_caller_binding_and_prevent_bearerless_impersonation() {
    let directory = tempfile::tempdir().expect("tempdir");
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let bound_session = test_session("session-settings-bound");
    let other_session = test_session("session-settings-parent");
    let bound = registry
        .mint_bound(bound_session.clone(), None)
        .expect("mint bound");
    let auth = format!("Bearer {}", bound.bearer_token());
    let mut config = api_config(test_identity().build(), directory.path());
    config.mcp_token_authenticator = Some(Arc::clone(&registry) as _);
    let api = ServedApi::tcp(&config).await;
    let url = api.url(McpEndpoint::Session);

    let bound_actor = serde_json::to_value(collaboration_protocol::ProviderIdentity::Session(
        bound_session.clone(),
    ))
    .expect("bound actor json");
    let other_actor = serde_json::to_value(collaboration_protocol::ProviderIdentity::Session(
        other_session,
    ))
    .expect("other actor json");
    let human_actor = serde_json::to_value(collaboration_protocol::ProviderIdentity::Human {
        human_id: message_board::HumanId::try_from("owner-human".to_owned()).expect("human id"),
    })
    .expect("human actor json");
    let target_json = serde_json::to_value(&bound_session).expect("target json");

    let settings_set_call = |id: u64, actor: serde_json::Value| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": "conversation_settings_set",
                "arguments": {
                    "target": target_json,
                    "actor": actor,
                    "setting": "mode",
                    "value": "plan"
                }
            }
        })
    };
    let settings_accept_call = |id: u64, actor: serde_json::Value| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": "conversation_settings_accept",
                "arguments": {
                    "target": target_json,
                    "actor": actor
                }
            }
        })
    };

    // 1. Authenticated Hop 1 session spoofing another session OR a human Owner -> callerMismatch.
    for (label, call) in [
        (
            "set/other-session",
            settings_set_call(1, other_actor.clone()),
        ),
        ("set/human-owner", settings_set_call(2, human_actor.clone())),
        ("accept/other-session", settings_accept_call(3, other_actor)),
        ("accept/human-owner", settings_accept_call(4, human_actor)),
    ] {
        let (status, body) = post_mcp(&url, Some(&auth), call).await;
        assert_eq!(status, StatusCode::OK, "{label}: {body}");
        assert_eq!(body["result"]["isError"], json!(true), "{label}: {body}");
        assert_eq!(
            body["result"]["structuredContent"]["kind"],
            json!("callerMismatch"),
            "{label} must fail closed with callerMismatch: {body}"
        );
    }

    // 2. Bearerless caller claiming a Hop-1-bound session's actor -> authenticationRequired.
    for (label, call) in [
        ("bearerless/set", settings_set_call(5, bound_actor.clone())),
        (
            "bearerless/accept",
            settings_accept_call(6, bound_actor.clone()),
        ),
    ] {
        let (status, body) = post_mcp(&url, None, call).await;
        assert_eq!(status, StatusCode::OK, "{label}: {body}");
        assert_eq!(body["result"]["isError"], json!(true), "{label}: {body}");
        assert_eq!(
            body["result"]["structuredContent"]["kind"],
            json!("authenticationRequired"),
            "{label} must fail closed with authenticationRequired: {body}"
        );
    }

    // 3. Authenticated Hop 1 session calling with its OWN matching actor passes the Hop 1 gate.
    for (label, call) in [
        ("matching/set", settings_set_call(7, bound_actor.clone())),
        ("matching/accept", settings_accept_call(8, bound_actor)),
    ] {
        let (status, body) = post_mcp(&url, Some(&auth), call).await;
        assert_eq!(status, StatusCode::OK, "{label}: {body}");
        let kind = &body["result"]["structuredContent"]["kind"];
        assert_ne!(kind, &json!("callerMismatch"), "{label}: {body}");
        assert_ne!(kind, &json!("authenticationRequired"), "{label}: {body}");
    }

    api.stop().await;
}
