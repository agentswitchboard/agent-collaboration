//! A chat admitted on this Mac over real HTTP and over the owner's socket, without any
//! credential: which calls make it the caller, and which leave it unproven.

use std::{collections::BTreeSet, sync::Arc};

use collaboration_protocol::{EndpointId, EndpointRef, McpEndpoint, SessionId, SessionRef};
use collaboration_service::SessionMcpTokenRegistry;
use reqwest::StatusCode;
use serde_json::{Value, json};
use switchboard_coordination_ports::keep_warm_tools::KEEP_WARM_OWNER_SOCKET_TOOLS;

use crate::api_test_harness::{ServedApi, TEST_SERVICE_ID, api_config, test_identity};
use crate::endpoint_tool_names;

const OPERATION: &str = "019f0000-0000-7000-8000-000000002520";

pub(crate) fn chat() -> SessionRef {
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
            (
                "workspace_sessions_list",
                json!({"callerSessionId": chat.session_id}),
            ),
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

/// The arguments with which `actor` calls each tool of the session server that names its caller,
/// and whether that tool wants to see proof of it.
pub(crate) fn session_tools_that_name_their_caller(
    actor: &SessionRef,
) -> Vec<(&'static str, bool, Value)> {
    let target = json!(actor);
    let create = |endpoint: &str| {
        json!({"operationId": OPERATION, "endpoint": {"serviceId": TEST_SERVICE_ID, "endpointId": endpoint},
            "workingDirectory": "/tmp", "access": "workspace-write", "createdBy": actor,
            "mode": "auto"})
    };
    let mut remote = create("claude-local");
    assert!(remote.is_object(), "expected create arguments");
    if let Value::Object(fields) = &mut remote {
        fields.insert(
            "targetMachineId".to_owned(),
            json!("019f0000-0000-7000-8000-000000002522"),
        );
    }
    let control = json!({"operationId": OPERATION, "target": target, "requestedBy": actor,
        "approver": actor});
    let with = |more: Value| {
        let mut arguments = control.clone();
        assert!(
            arguments.is_object() && more.is_object(),
            "expected argument maps"
        );
        if let (Value::Object(fields), Value::Object(extra)) = (&mut arguments, more) {
            fields.extend(extra);
        }
        arguments
    };
    let policy = json!({"access": "workspace-write"});
    vec![
        (
            "workspace_sessions_list",
            true,
            json!({"callerSessionId": actor.session_id}),
        ),
        ("conversation_create", true, create("claude-local")),
        ("conversation_create", true, remote),
        (
            "conversation_create_and_prompt",
            true,
            json!({"create": create("claude-local"),
                "message": {"kind": "agent", "sender": actor, "text": "first"}}),
        ),
        ("conversation_close", true, control.clone()),
        ("conversation_reopen", true, control.clone()),
        (
            "conversation_settings_set",
            true,
            json!({"target": target, "actor": actor, "setting": "model", "value": "m"}),
        ),
        (
            "conversation_settings_accept",
            true,
            json!({"target": target, "actor": actor}),
        ),
        (
            "conversation_prompt",
            false,
            with(json!({"message": {"kind": "agent", "sender": actor, "text": "next"}})),
        ),
        (
            "conversation_cancel",
            false,
            with(json!({"targetOperationId": OPERATION})),
        ),
        (
            "conversation_load",
            false,
            with(json!({"workingDirectory": "/tmp", "access": "workspace-write"})),
        ),
        (
            "conversation_resume",
            false,
            with(json!({"workingDirectory": "/tmp", "requestedPolicy": policy})),
        ),
    ]
}

/// The tools of the session server in which nobody says who calls. No proof of a session is
/// missing there; the reads and commands of the clients take credentials of their own.
pub(crate) const SESSION_TOOLS_WITHOUT_A_CALLER: [&str; 39] = [
    "conversation_operation_reconcile",
    "conversation_operation_show",
    "conversation_operation_wait",
    "endpoints_list",
    "events_observe",
    "installation_show",
    "provider_session_inspect",
    "provider_sessions_list",
    "session_account_options",
    "session_account_switch",
    "session_capabilities",
    "session_command_body_range",
    "session_command_stage_append",
    "session_command_stage_begin",
    "session_command_stage_cancel",
    "session_command_stage_finalize",
    "session_command_status",
    "session_command_submit",
    "session_files_find",
    "session_inspect",
    "session_read_follow",
    "session_read_inspect",
    "session_read_load",
    "session_read_load_query",
    "session_read_page",
    "session_read_search",
    "session_read_waiting_approvals",
    "session_rename",
    "session_settings_change",
    "session_side_question",
    "session_side_question_cancel",
    "session_side_question_status",
    "session_side_fork",
    "session_side_keep",
    "session_side_dispose",
    "session_side_status",
    "session_start_options",
    "sessions_list",
    "turn_interrupt",
];

async fn refusal_of(api: &ServedApi, endpoint: McpEndpoint, tool: &str, arguments: Value) -> Value {
    let (status, body) = api
        .post_to(
            endpoint,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                "name": tool, "arguments": arguments}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{tool}");
    body["result"]["structuredContent"].clone()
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
    let names_the_server = |refusal: &Value, tool: &str, server: &str| {
        assert_eq!(
            refusal["kind"], "authenticationRequired",
            "{tool}: {refusal}"
        );
        assert_eq!(refusal["effect"], "none", "{tool}");
        assert!(
            refusal["message"].as_str().is_some_and(|message| {
                message.ends_with(&format!("Use the same tool of `{server}`."))
            }),
            "{tool}: {refusal}"
        );
    };

    // Every tool of these two takes its caller from one argument, except the owner's own.
    for (endpoint, server) in [
        (McpEndpoint::Coordination, "router-coordination"),
        (McpEndpoint::Workspace, "router-workspace"),
    ] {
        for tool in endpoint_tool_names(endpoint) {
            if KEEP_WARM_OWNER_SOCKET_TOOLS.contains(&tool.as_str()) {
                continue;
            }
            let named = json!({"callerSessionId": session.session_id});
            let refusal = refusal_of(&api, endpoint, &tool, named).await;
            names_the_server(&refusal, &tool, server);
        }
    }
    let mut seen = BTreeSet::from(SESSION_TOOLS_WITHOUT_A_CALLER.map(str::to_owned));
    for (tool, wants_proof, arguments) in session_tools_that_name_their_caller(&session) {
        let refusal = refusal_of(&api, McpEndpoint::Session, tool, arguments).await;
        if wants_proof {
            names_the_server(&refusal, tool, "router-session");
            if tool == "workspace_sessions_list" {
                assert!(refusal.get("operationId").is_none());
            } else if !tool.starts_with("conversation_settings_") {
                assert_eq!(refusal["operationId"], OPERATION, "{tool}");
            }
        } else {
            for kind in ["authenticationRequired", "notAuthorized"] {
                assert_ne!(refusal["kind"], kind, "{tool}: {refusal}");
            }
        }
        seen.insert(tool.to_owned());
    }
    let served = BTreeSet::from_iter(endpoint_tool_names(McpEndpoint::Session));
    assert_eq!(seen, served, "a tool is not looked at here");
    api.stop().await;
}

/// The Router did not start this chat, so no server sends a token for it.
#[tokio::test]
async fn a_chat_that_a_person_opened_keeps_the_refusals_of_the_session_tools() {
    let directory = tempfile::tempdir().expect("tempdir");
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let chat = chat();
    registry.require_bearer_token(&chat);
    let mut config = api_config(test_identity().build(), directory.path());
    config.mcp_token_authenticator = Some(registry);
    let api = ServedApi::tcp(&config).await;

    let mut refused = 0;
    for (tool, wants_proof, arguments) in session_tools_that_name_their_caller(&chat) {
        if !wants_proof {
            continue;
        }
        let is_remote = arguments.get("targetMachineId").is_some();
        let refusal = refusal_of(&api, McpEndpoint::Session, tool, arguments).await;
        let (kind, says) = match tool {
            "conversation_close" | "conversation_reopen" => (
                "notAuthorized",
                "Close and Reopen require the local owner socket",
            ),
            "workspace_sessions_list"
            | "conversation_settings_set"
            | "conversation_settings_accept" => {
                ("authenticationRequired", "`codex-router session admit`")
            }
            _ if is_remote => (
                "authenticationRequired",
                "cross-Mac conversation creation requires",
            ),
            _ => (
                "authenticationRequired",
                "managed provider conversation creation requires",
            ),
        };
        assert_eq!(refusal["kind"], kind, "{tool}: {refusal}");
        assert!(
            refusal["message"]
                .as_str()
                .is_some_and(|message| message.contains(says)),
            "{tool}: {refusal}"
        );
        refused += 1;
    }
    assert_eq!(refused, 8);
    api.stop().await;
}
