//! A chat admitted on this Mac over real HTTP and over the owner's socket, without any
//! credential: which calls make it the caller, and which leave it unproven.

use std::sync::Arc;

use collaboration_protocol::{EndpointId, EndpointRef, McpEndpoint, SessionId, SessionRef};
use collaboration_service::SessionMcpTokenRegistry;
use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::api_test_harness::{ServedApi, TEST_SERVICE_ID, api_config, test_identity};

fn chat() -> SessionRef {
    SessionRef {
        endpoint: EndpointRef {
            service_id: TEST_SERVICE_ID.to_owned().try_into().expect("service"),
            endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint"),
        },
        session_id: SessionId::try_from("admitted-chat".to_owned()).expect("session"),
    }
}

/// The kind the tool answered; the served application has no stores, so a believed caller
/// reaches the tool's own answer about that.
async fn answered_kind(api: &ServedApi, tool: &str, arguments: Value) -> String {
    api.call_tool(tool, arguments)
        .await
        .structured_content
        .and_then(|answer| {
            // The workspace tools keep their own refusal's kind in the result's code.
            answer
                .get("kind")
                .or_else(|| answer.pointer("/result/code/kind"))?
                .as_str()
                .map(str::to_owned)
        })
        .unwrap_or_else(|| panic!("{tool} answered no kind"))
}

#[tokio::test]
async fn an_admitted_chat_that_names_itself_passes_on_the_local_listener_and_the_owners_socket() {
    let directory = tempfile::tempdir().expect("tempdir");
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let chat = chat();
    registry.require_bearer_token(&chat);
    registry.admit_interactive_chat(&chat);
    let mut config = api_config(test_identity().build(), directory.path());
    config.mcp_token_authenticator = Some(registry);
    let local = ServedApi::tcp(&config).await;
    let owner = ServedApi::unix(&config, &directory.path().join("control.sock"));

    for api in [&local, &owner] {
        for (tool, arguments) in [
            ("approval_list", json!({"callerSessionId": chat.session_id})),
            ("message_inbox", json!({"callerSessionId": chat.session_id})),
            (
                "workspace_list",
                json!({"callerSessionId": chat.session_id, "includeArchived": false,
                    "cursor": {"order": "oldestFirst", "position": null}, "limit": 20}),
            ),
            (
                "conversation_settings_accept",
                json!({"target": chat, "actor": chat}),
            ),
        ] {
            let kind = answered_kind(api, tool, arguments).await;
            assert_ne!(kind, "authenticationRequired", "{tool}");
        }

        // The chat did not say who it is: nobody is guessed.
        assert_eq!(
            answered_kind(api, "approval_list", json!({})).await,
            "authenticationRequired"
        );
    }

    // The owner's keep-warm tools stay with the owner's socket.
    let (_, refused) = local
        .post_to(
            McpEndpoint::Coordination,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                "name": "keep_warm_set",
                "arguments": {
                    "callerSessionId": chat.session_id,
                    "scope": {"kind": "org"},
                    "harness": "cursor",
                    "policy": {"kind": "enabled", "everyMinutes": 4, "forHours": 2}
                }
            }}),
        )
        .await;
    assert_eq!(
        refused["result"]["structuredContent"],
        json!({"kind": "refused", "value": {"kind": "ownerSocketRequired"}})
    );

    config.shutdown.cancel();
    local.stop().await;
    owner.stop().await;
}

#[tokio::test]
async fn a_chat_that_is_only_marked_for_admission_is_told_how_to_join() {
    let directory = tempfile::tempdir().expect("tempdir");
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let chat = chat();
    registry.require_bearer_token(&chat);
    let mut config = api_config(test_identity().build(), directory.path());
    config.mcp_token_authenticator = Some(registry);
    let api = ServedApi::tcp(&config).await;

    for tool in ["approval_list", "message_inbox"] {
        let (status, body) = api
            .post_to(
                McpEndpoint::Coordination,
                &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                    "name": tool, "arguments": {"callerSessionId": chat.session_id}}}),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let refusal = &body["result"]["structuredContent"];
        assert_eq!(refusal["kind"], "authenticationRequired", "{tool}");
        assert!(
            refusal["message"]
                .as_str()
                .is_some_and(|message| message.contains("`codex-router session admit`")),
            "{tool}: {refusal}"
        );
    }
    api.stop().await;
}

/// Where a program shows both sets of our tools, a session that the Router started can call
/// the one without its token. It is told which server to use.
#[tokio::test]
async fn a_session_of_the_routers_is_told_which_server_sends_its_token() {
    let directory = tempfile::tempdir().expect("tempdir");
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let session = chat();
    let _token = registry.mint_bound(session.clone(), None).expect("token");
    let mut config = api_config(test_identity().build(), directory.path());
    config.mcp_token_authenticator = Some(registry);
    let api = ServedApi::tcp(&config).await;
    let named = json!({"callerSessionId": session.session_id});
    for (endpoint, tool, arguments, server) in [
        (
            McpEndpoint::Coordination,
            "message_inbox",
            named.clone(),
            "router-coordination",
        ),
        (
            McpEndpoint::Coordination,
            "approval_list",
            named.clone(),
            "router-coordination",
        ),
        (
            McpEndpoint::Workspace,
            "workspace_list",
            named,
            "router-workspace",
        ),
        (
            McpEndpoint::Session,
            "conversation_settings_accept",
            json!({"target": session, "actor": session}),
            "router-session",
        ),
    ] {
        let (_, body) = api
            .post_to(
                endpoint,
                &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                    "name": tool, "arguments": arguments}}),
            )
            .await;
        let refusal = &body["result"]["structuredContent"];
        assert_eq!(refusal["kind"], "authenticationRequired", "{tool}: {body}");
        assert_eq!(refusal["effect"], "none");
        let message = refusal["message"].as_str().expect("message");
        assert!(
            message.ends_with(&format!("Use the same tool of `{server}`.")),
            "{tool}: {message}"
        );
    }
    api.stop().await;
}
