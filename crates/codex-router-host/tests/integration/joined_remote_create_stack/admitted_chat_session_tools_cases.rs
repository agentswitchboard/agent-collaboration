//! A chat its owner opened directly and admitted uses the session tools over plain HTTP: it
//! names itself, sends no `Authorization` header, and starts, prompts, sets, closes and
//! reopens its own delegates, on this Mac and on another one. Real Tokio Central, real
//! admission, the real API router and a scripted ACP peer.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Joined E2E cases fail immediately on broken fixture preconditions."
)]

use collaboration_protocol::{EndpointId, EndpointRef, SESSION_MCP_PATH, SessionId, SessionRef};
use serde_json::{Value, json};
use switchboard_session_registration::InteractiveAdmissionInput;

use super::fixture::{MacNode, TwoMacRemoteCreateStack};
use super::fixture_admissions::admit_approved;
use super::fixture_central_rows::delegates_of;

const CHAT: &str = "header-free-claude-chat";

/// One session tool call without any `Authorization` header, which must succeed.
async fn succeeds(mac: &MacNode, tool: &str, arguments: Value) -> Value {
    let answer = mac
        .mcp_call_with_tokens(
            mac.mcp_tokens.clone(),
            SESSION_MCP_PATH,
            None,
            tool,
            arguments,
        )
        .await;
    assert!(
        answer.get("result").is_some() && answer.pointer("/result/isError") != Some(&json!(true)),
        "{tool} without a header: {answer}"
    );
    answer
        .pointer("/result/structuredContent")
        .unwrap_or_else(|| panic!("{tool} answered no content: {answer}"))
        .clone()
}

/// Submits a close or reopen and waits for it to settle as `settled`.
async fn settles(mac: &MacNode, tool: &str, arguments: Value, settled: &str) {
    let operation_id = arguments.get("operationId").unwrap().clone();
    succeeds(mac, tool, arguments).await;
    let waited = succeeds(
        mac,
        "conversation_operation_wait",
        json!({"operationId": operation_id, "timeoutSeconds": 15}),
    )
    .await;
    assert!(
        waited.to_string().contains(&format!(r#""{settled}""#)),
        "{tool}: {waited}"
    );
}

#[tokio::test]
async fn an_admitted_chat_drives_its_delegates_over_http_without_a_header() {
    // Arrange: a Claude Code chat its owner opened and admitted.
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac = &stack.mac_a;
    let admitted = admit_approved(
        &stack.central,
        &mac.interactive,
        InteractiveAdmissionInput {
            session_id: CHAT.to_owned(),
            workspace_id: stack.workspace_a.as_str().to_owned(),
            harness: Some("claude".to_owned()),
            approval_id: None,
        },
    )
    .await
    .unwrap();
    let chat = SessionRef {
        endpoint: EndpointRef {
            service_id: mac.endpoint.service_id.clone(),
            endpoint_id: EndpointId::try_from("claude-local".to_owned()).unwrap(),
        },
        session_id: SessionId::try_from(CHAT.to_owned()).unwrap(),
    };
    let create = |operation_id: &str, on: &MacNode| {
        json!({
            "operationId": operation_id,
            "endpoint": {"serviceId": on.endpoint.service_id, "endpointId": "claude-local"},
            "workingDirectory": on.root.path(),
            "access": "workspace-write",
            "mode": "acceptEdits",
            "createdBy": &chat,
        })
    };

    // Act: a plain create, a create on the other Mac, and a create that prompts at once.
    succeeds(
        mac,
        "conversation_create",
        create("019a0000-0000-7000-8000-000000004201", mac),
    )
    .await;
    let mut remote = create("019a0000-0000-7000-8000-000000004202", &stack.mac_b);
    remote.as_object_mut().unwrap().insert(
        "targetMachineId".to_owned(),
        json!(stack.mac_b.machine_id.as_str()),
    );
    succeeds(mac, "conversation_create", remote).await;
    let prompted = succeeds(
        mac,
        "conversation_create_and_prompt",
        json!({
            "create": create("019a0000-0000-7000-8000-000000004203", mac),
            "promptOperationId": "019a0000-0000-7000-8000-000000004204",
            "message": {"kind": "humanUser", "text": "first task"},
        }),
    )
    .await;

    // Assert: Central holds all three delegates under the admitted chat.
    let delegates = delegates_of(&stack, admitted.central_session_id.as_str()).await;
    let on = |machine: &MacNode| {
        delegates
            .iter()
            .filter(|(held_by, _)| held_by == machine.machine_id.as_str())
            .count()
    };
    assert_eq!((on(mac), on(&stack.mac_b)), (2, 1), "{delegates:?}");

    // Act and assert: the chat goes on working with the delegate it created and prompted.
    let target = prompted
        .pointer("/prompt/target")
        .unwrap_or_else(|| panic!("no prompted delegate: {prompted}"))
        .clone();
    succeeds(
        mac,
        "conversation_prompt",
        json!({
            "operationId": "019a0000-0000-7000-8000-000000004205",
            "target": target,
            "requestedBy": &chat,
            "message": {"kind": "humanUser", "text": "second task"},
        }),
    )
    .await;
    succeeds(
        mac,
        "conversation_settings_set",
        json!({"target": target, "actor": &chat, "setting": "mode", "value": "plan"}),
    )
    .await;
    succeeds(
        mac,
        "conversation_settings_accept",
        json!({"target": target, "actor": &chat}),
    )
    .await;
    let control = |operation_id: &str| {
        json!({
            "operationId": operation_id,
            "target": target,
            "requestedBy": &chat,
            "approver": &chat,
        })
    };
    settles(
        mac,
        "conversation_close",
        control("019a0000-0000-7000-8000-000000004206"),
        "closed",
    )
    .await;
    settles(
        mac,
        "conversation_reopen",
        control("019a0000-0000-7000-8000-000000004207"),
        "reopened",
    )
    .await;

    stack.close().await;
}
