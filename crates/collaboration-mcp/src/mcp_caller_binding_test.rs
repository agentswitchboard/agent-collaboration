use super::*;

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
    // The Router started this session, so the refusal names the server that sends its token.
    assert!(
        guidance.ends_with("Use the same tool of `router-coordination`."),
        "{guidance}"
    );
    assert!(!guidance.contains("agent-collaboration"), "{guidance}");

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
    // The Router started this session, so the refusal names the server that sends its token.
    assert!(
        guidance.ends_with("Use the same tool of `router-workspace`."),
        "{guidance}"
    );
    assert!(!guidance.contains("agent-collaboration"), "{guidance}");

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
