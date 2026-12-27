//! Whom the local MCP listener does not believe without a header, although a chat admitted on
//! the same Mac is believed: a session the Router started, a chat whose owner has not decided
//! or that belongs to an earlier enrollment, any chat before the stored admissions are read,
//! and an admitted chat named wrongly or by a person. Real Tokio Central, real admission and
//! the real API router.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Joined E2E cases fail immediately on broken fixture preconditions."
)]

use std::sync::Arc;

use collaboration_protocol::{
    COORDINATION_MCP_PATH, EndpointId, EndpointRef, SESSION_MCP_PATH, SessionId, SessionRef,
    WORKSPACE_MCP_PATH,
};
use collaboration_service::SessionMcpTokenRegistry;
use serde_json::{Value, json};
use switchboard_session_registration::{InteractiveAdmissionInput, InteractiveAdmissionRefusal};

use super::fixture::{MacNode, TwoMacRemoteCreateStack};
use super::fixture_admissions::{admit_approved, raise_admission_approval};

const CHAT: &str = "believed-claude-chat";

fn chat_on(mac: &MacNode, endpoint_id: &str, session_id: &str) -> SessionRef {
    SessionRef {
        endpoint: EndpointRef {
            service_id: mac.endpoint.service_id.clone(),
            endpoint_id: EndpointId::try_from(endpoint_id.to_owned()).unwrap(),
        },
        session_id: SessionId::try_from(session_id.to_owned()).unwrap(),
    }
}

fn input(
    stack: &TwoMacRemoteCreateStack,
    session_id: &str,
    harness: &str,
) -> InteractiveAdmissionInput {
    InteractiveAdmissionInput {
        session_id: session_id.to_owned(),
        workspace_id: stack.workspace_a.as_str().to_owned(),
        harness: Some(harness.to_owned()),
        approval_id: None,
    }
}

fn create(mac: &MacNode, operation_id: &str, created_by: &Value) -> Value {
    json!({
        "operationId": operation_id,
        "endpoint": {"serviceId": mac.endpoint.service_id, "endpointId": "claude-local"},
        "workingDirectory": mac.root.path(),
        "access": "workspace-write",
        "mode": "acceptEdits",
        "createdBy": created_by,
    })
}

/// One call of each tool family that names `session`, by its ID or its whole reference.
fn calls_naming(mac: &MacNode, session: &SessionRef) -> Vec<(&'static str, &'static str, Value)> {
    let by_id = json!({"callerSessionId": session.session_id});
    let by_reference = json!(session);
    vec![
        (COORDINATION_MCP_PATH, "approval_list", by_id.clone()),
        (COORDINATION_MCP_PATH, "wake_list", by_id.clone()),
        (COORDINATION_MCP_PATH, "message_inbox", by_id),
        (
            WORKSPACE_MCP_PATH,
            "workspace_list",
            json!({"callerSessionId": session.session_id, "includeArchived": false,
                "cursor": {"order": "oldestFirst", "position": null}, "limit": 20}),
        ),
        (
            SESSION_MCP_PATH,
            "conversation_create",
            create(mac, "019a0000-0000-7000-8000-000000004301", &by_reference),
        ),
        (
            SESSION_MCP_PATH,
            "conversation_create_and_prompt",
            json!({
                "create": create(mac, "019a0000-0000-7000-8000-000000004302", &by_reference),
                "message": {"kind": "humanUser", "text": "must not run"},
            }),
        ),
        (
            SESSION_MCP_PATH,
            "conversation_settings_accept",
            json!({"target": session, "actor": session}),
        ),
    ]
}

async fn refusal(
    mac: &MacNode,
    tokens: &Arc<SessionMcpTokenRegistry>,
    bearer: Option<&str>,
    (path, tool, arguments): (&str, &str, Value),
) -> String {
    let answer = mac
        .mcp_call_with_tokens(tokens.clone(), path, bearer, tool, arguments)
        .await;
    assert_eq!(
        answer.pointer("/result/isError"),
        Some(&json!(true)),
        "{tool} must be refused: {answer}"
    );
    // The workspace tools keep their own refusal's kind in the result's code.
    answer
        .pointer("/result/structuredContent/kind")
        .or_else(|| answer.pointer("/result/structuredContent/result/code/kind"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{tool} answered no kind: {answer}"))
        .to_owned()
}

/// Every family refuses a header-free call naming `session` before anything runs.
async fn assert_nobody_may_name(
    mac: &MacNode,
    tokens: &Arc<SessionMcpTokenRegistry>,
    session: &SessionRef,
) {
    for call in calls_naming(mac, session) {
        let tool = call.1;
        assert_eq!(
            refusal(mac, tokens, None, call).await,
            "authenticationRequired",
            "{tool} naming {session:?}"
        );
    }
}

/// The admitted chat's own create without a header succeeds; answers the delegate.
async fn assert_believed(
    mac: &MacNode,
    tokens: &Arc<SessionMcpTokenRegistry>,
    chat: &SessionRef,
    operation_id: &str,
) -> Value {
    let answer = mac
        .mcp_call_with_tokens(
            tokens.clone(),
            SESSION_MCP_PATH,
            None,
            "conversation_create",
            create(mac, operation_id, &json!(chat)),
        )
        .await;
    assert!(
        answer.get("result").is_some() && answer.pointer("/result/isError") != Some(&json!(true)),
        "{answer}"
    );
    answer
        .pointer("/result/structuredContent/target")
        .unwrap_or_else(|| panic!("no delegate: {answer}"))
        .clone()
}

#[tokio::test]
async fn a_router_session_is_never_believed_without_its_header_even_after_an_admit_was_tried() {
    // Arrange: a session the Router started, and a chat its owner opened and admitted.
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac = &stack.mac_a;
    let (router_session, _, router_token) = mac
        .start_operator_session(
            "019a0000-0000-7000-8000-000000004311",
            stack.workspace_a.clone(),
            mac.root.path(),
        )
        .await;
    let chat = chat_on(mac, "claude-local", CHAT);
    admit_approved(
        &stack.central,
        &mac.interactive,
        input(&stack, CHAT, "claude"),
    )
    .await
    .unwrap();

    // Act and assert: nobody may name the Router's session without its header, and trying to
    // admit it, under its own harness or another, changes nothing.
    assert_nobody_may_name(mac, &mac.mcp_tokens, &router_session).await;
    let router_session_id = String::from(router_session.session_id.clone());
    for harness in ["claude", "cursor"] {
        let refused = mac
            .interactive
            .admit(input(&stack, &router_session_id, harness))
            .await;
        assert!(
            matches!(refused, Err(InteractiveAdmissionRefusal::Admission(_))),
            "{harness}: {refused:?}"
        );
        assert_nobody_may_name(mac, &mac.mcp_tokens, &router_session).await;
    }

    // With its own header, the Router's session cannot act as the admitted chat.
    for call in calls_naming(mac, &chat) {
        let tool = call.1;
        let expected = match tool {
            "conversation_create" | "conversation_create_and_prompt" => "authenticationRequired",
            _ => "callerMismatch",
        };
        assert_eq!(
            refusal(mac, &mac.mcp_tokens, Some(&router_token), call).await,
            expected,
            "{tool}"
        );
    }

    stack.close().await;
}

#[tokio::test]
async fn an_admitted_chat_is_believed_only_under_its_whole_reference_and_never_through_a_person() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac = &stack.mac_a;
    let chat = chat_on(mac, "claude-local", CHAT);
    admit_approved(
        &stack.central,
        &mac.interactive,
        input(&stack, CHAT, "claude"),
    )
    .await
    .unwrap();

    // The right ID under another endpoint, and under another service.
    let mut other_service = chat.clone();
    other_service.endpoint.service_id = stack.mac_b.endpoint.service_id.clone();
    for named_wrongly in [chat_on(mac, "cursor-local", CHAT), other_service] {
        for call in calls_naming(mac, &named_wrongly)
            .into_iter()
            .filter(|(path, ..)| *path == SESSION_MCP_PATH)
        {
            let tool = call.1;
            // A create refuses a creator of another service before it asks who calls.
            let expected = if tool == "conversation_create"
                && named_wrongly.endpoint.service_id != chat.endpoint.service_id
            {
                "invalidRequest"
            } else {
                "authenticationRequired"
            };
            assert_eq!(
                refusal(mac, &mac.mcp_tokens, None, call).await,
                expected,
                "{tool} naming {named_wrongly:?}"
            );
        }
    }

    // A person, in each form the session tools accept, asking about the chat's own delegate.
    let delegate = assert_believed(
        mac,
        &mac.mcp_tokens,
        &chat,
        "019a0000-0000-7000-8000-000000004323",
    )
    .await;
    let person = json!({"humanId": "somebody"});
    for (tool, arguments, expected) in [
        (
            "conversation_create",
            create(
                mac,
                "019a0000-0000-7000-8000-000000004321",
                &json!({"kind": "human", "humanId": "somebody"}),
            ),
            "authenticationRequired",
        ),
        (
            "conversation_settings_set",
            json!({"target": delegate, "actor": person, "setting": "mode", "value": "plan"}),
            "wrongActor",
        ),
        (
            "conversation_close",
            json!({"operationId": "019a0000-0000-7000-8000-000000004322", "target": delegate,
                "requestedBy": person, "approver": person}),
            "notAuthorized",
        ),
    ] {
        assert_eq!(
            refusal(
                mac,
                &mac.mcp_tokens,
                None,
                (SESSION_MCP_PATH, tool, arguments)
            )
            .await,
            expected,
            "{tool} by a person"
        );
    }

    stack.close().await;
}

#[tokio::test]
async fn only_completed_admissions_of_the_active_enrollment_are_believed_and_only_once_read() {
    // Arrange: an admitted chat, one of an earlier enrollment and one the owner has not decided.
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac = &stack.mac_a;
    let (earlier, waiting) = ("earlier-enrollment-chat", "undecided-chat");
    for session_id in [CHAT, earlier] {
        admit_approved(
            &stack.central,
            &mac.interactive,
            input(&stack, session_id, "claude"),
        )
        .await
        .unwrap();
    }
    raise_admission_approval(&mac.interactive, input(&stack, waiting, "claude"))
        .await
        .unwrap()
        .unwrap();
    mac.alter_credentials(
        "UPDATE session_credentials SET enrollment_id = ? WHERE agent_session_id = ?",
        ["019f0000-0000-7000-8000-0000000e0002", earlier],
    )
    .await;
    let believed = chat_on(mac, "claude-local", CHAT);

    // Act: a restarted Host has read no stored admission yet.
    let tokens = Arc::new(SessionMcpTokenRegistry::new());
    let restarted = mac.restarted_admission(mac.restarted_credentials(), tokens.clone());

    // Assert: it believes nobody.
    for (path, tool, arguments) in calls_naming(mac, &believed) {
        let answer = mac
            .mcp_call_with_tokens(tokens.clone(), path, None, tool, arguments)
            .await;
        assert_eq!(
            answer.pointer("/result/isError"),
            Some(&json!(true)),
            "{tool} before the stored admissions are read: {answer}"
        );
    }

    // Act: the reload succeeds.
    restarted.reload_bearers().await.unwrap();

    // Assert
    assert_believed(
        mac,
        &tokens,
        &believed,
        "019a0000-0000-7000-8000-000000004331",
    )
    .await;
    assert_nobody_may_name(mac, &tokens, &chat_on(mac, "claude-local", earlier)).await;
    let undecided = chat_on(mac, "claude-local", waiting);
    for call in calls_naming(mac, &undecided) {
        let tool = call.1;
        let refused = refusal(mac, &tokens, None, call).await;
        assert!(!refused.is_empty(), "{tool} by an undecided chat");
    }

    stack.close().await;
}
