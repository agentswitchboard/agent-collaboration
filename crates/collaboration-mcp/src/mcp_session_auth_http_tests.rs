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
async fn managed_create_tools_refuse_unproven_callers_and_missing_lifecycle() {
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
        let mut custom = arguments.clone();
        let input = if name == "conversation_create" {
            &mut custom
        } else {
            &mut custom["create"]
        };
        input["endpoint"]["endpointId"] = json!("acp-my-agent-local");
        let (status, body) = post_mcp(&url, None, tool_call(2, name, custom)).await;
        assert_eq!(status, StatusCode::OK);
        let error = &body["result"]["structuredContent"];
        assert_eq!(error["kind"], "authenticationRequired", "{body}");
        assert_eq!(error["stage"], "validation");
        assert_eq!(error["effect"], "none");
        assert_eq!(error["operationId"], create["operationId"]);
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

#[path = "mcp_caller_binding_test.rs"]
mod caller_binding;

async fn limited_api(
    slots: usize,
    waiters: usize,
) -> (tempfile::TempDir, Arc<SessionMcpTokenRegistry>, ServedApi) {
    let root = tempfile::tempdir().unwrap();
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let mut config = api_config(test_identity().build(), root.path());
    config.mcp_token_authenticator = Some(registry.clone());
    config.concurrent_requests = slots;
    let api = ServedApi::tcp_with_pending_waiters(&config, waiters).await;
    (root, registry, api)
}

fn mint_token(registry: &SessionMcpTokenRegistry) -> PendingSessionMcpToken {
    registry
        .mint_pending(test_endpoint(), OperationId::generate(), None)
        .unwrap()
}

async fn assert_listed(request: JoinHandle<(StatusCode, Value)>) {
    let (status, body) = request.await.unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["result"]["isError"], false, "{body}");
}

fn list_endpoints(api: &ServedApi, token: &str) -> JoinHandle<(StatusCode, Value)> {
    spawn_post(
        api.url(McpEndpoint::Session),
        token,
        tool_call(1, "endpoints_list", json!({})),
    )
}

async fn assert_bound_capacity(registry: &SessionMcpTokenRegistry, api: &ServedApi) {
    let bearer = registry.mint_bound(test_session("bound"), None).unwrap();
    assert_listed(list_endpoints(api, bearer.bearer_token())).await;
}

#[tokio::test]
async fn pending_bearer_tool_calls_beyond_listener_capacity_do_not_starve_bound_callers() {
    let (_root, registry, api) = limited_api(2, 4).await;
    let groups = ["first", "second"].map(|id| {
        let token = mint_token(&registry);
        let calls = [0, 1].map(|_| list_endpoints(&api, token.bearer_token()));
        (id, token, calls)
    });
    for (_, token, _) in &groups {
        until_requests_wait(&registry, token, 2).await;
    }
    assert_bound_capacity(&registry, &api).await;
    for (id, token, calls) in groups {
        assert_eq!(registry.pending_bind_waiters(&token.handle()), 2);
        assert!(registry.bind_pending(&token.handle(), test_session(id)));
        for call in calls {
            assert_listed(call).await;
        }
    }
    api.stop().await;
}

#[tokio::test]
async fn excess_pending_bearer_waiters_shed_without_affecting_bound_callers() {
    let (_root, registry, api) = limited_api(1, 2).await;
    let token = mint_token(&registry);
    let calls = [0, 1].map(|_| list_endpoints(&api, token.bearer_token()));
    until_requests_wait(&registry, &token, 2).await;
    let (status, body) = list_endpoints(&api, token.bearer_token()).await.unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], 1);
    assert_eq!(body["result"]["isError"], true);
    let detail = &body["result"]["structuredContent"];
    assert_eq!(detail["kind"], "overloaded");
    assert_eq!(detail["effect"], "none");
    assert_bound_capacity(&registry, &api).await;
    registry.revoke_pending(&token.handle());
    for call in calls {
        let (status, body) = call.await.unwrap();
        assert_pending_rejection(status, &body);
    }
    api.stop().await;
}

#[tokio::test]
async fn pending_bearer_session_read_tool_on_non_session_endpoint_cannot_starve_capacity() {
    for endpoint in [McpEndpoint::Coordination, McpEndpoint::Session] {
        let (_root, registry, api) = limited_api(1, 1).await;
        let token = mint_token(&registry);
        let call = spawn_post(
            api.url(endpoint),
            token.bearer_token(),
            tool_call(42, "session_read_page", json!({})),
        );
        until_requests_wait(&registry, &token, 1).await;
        assert_bound_capacity(&registry, &api).await;
        assert!(!call.is_finished());
        registry.revoke_pending(&token.handle());
        let (status, body) = call.await.unwrap();
        assert_pending_rejection(status, &body);
        api.stop().await;
    }
}

#[tokio::test]
async fn pending_bearer_tool_discovery_bypasses_pending_wait() {
    let (_root, registry, api) = limited_api(1, 0).await;
    let token = mint_token(&registry);
    let (status, body) = spawn_post(
        api.url(McpEndpoint::Session),
        token.bearer_token(),
        json!({"jsonrpc":"2.0","id":42,"method":"tools/list"}),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["result"]["tools"]
            .as_array()
            .is_some_and(|tools| !tools.is_empty())
    );
    assert_eq!(registry.pending_bind_waiters(&token.handle()), 0);
    api.stop().await;
}

#[tokio::test]
async fn resolve_agent_caller_refuses_unsettled_bearer_without_waiting() {
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let token = mint_token(&registry);
    let mut headers = http::HeaderMap::new();
    headers.insert(
        AUTHORIZATION,
        format!("Bearer {}", token.bearer_token()).parse().unwrap(),
    );
    let auth: Arc<dyn collaboration_contracts::SessionMcpTokenAuthenticator> = registry.clone();
    let caller =
        crate::session_read_admission::verify_request_credentials(&headers, Some(&auth), None)
            .await
            .unwrap();
    assert!(matches!(
        caller,
        crate::session_read_admission::VerifiedHttpCaller::PendingAgent(_)
    ));
    let Err(error) = crate::mcp_server::caller_auth::resolve_agent_caller(caller) else {
        panic!("pending caller admitted");
    };
    let detail = error.structured_content.unwrap();
    assert_eq!(detail["kind"], "authenticationRequired");
    assert_eq!(detail["effect"], "none");
    assert_eq!(registry.pending_bind_waiters(&token.handle()), 0);
}

#[test]
fn pending_bypass_matches_the_configured_session_intercept() {
    use crate::mcp_server::is_intercepted_session_tool_call as intercepted;
    for endpoint in McpEndpoint::ALL {
        for reads in [false, true] {
            for commands in [false, true] {
                let session = endpoint == McpEndpoint::Session && reads;
                assert_eq!(
                    intercepted(endpoint.path(), "session_read_page", reads, commands),
                    session
                );
                assert_eq!(
                    intercepted(endpoint.path(), "session_command_submit", reads, commands),
                    session && commands
                );
                assert!(!intercepted(
                    endpoint.path(),
                    "endpoints_list",
                    reads,
                    commands
                ));
            }
        }
    }
}

#[tokio::test]
async fn a_custom_agent_token_identifies_only_its_bound_session() {
    let directory = tempfile::tempdir().unwrap();
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let mut session = test_session("configured");
    session.endpoint.endpoint_id = "acp-example-local".to_owned().try_into().unwrap();
    let bearer = registry.mint_bound(session, None).unwrap();
    let auth = format!("Bearer {}", bearer.bearer_token());
    let mut config = api_config(test_identity().build(), directory.path());
    config.mcp_token_authenticator = Some(registry);
    let api = ServedApi::tcp(&config).await;
    for caller in ["configured", "host-parent"] {
        let (status, body) = post_mcp(
            &api.url(McpEndpoint::Coordination),
            Some(&auth),
            tool_call(1, "message_inbox", json!({"callerSessionId":caller})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let kind = &body["result"]["structuredContent"]["kind"];
        assert_ne!(kind, "authenticationRequired");
        assert_eq!(kind == "callerMismatch", caller == "host-parent");
    }
    api.stop().await;
}
