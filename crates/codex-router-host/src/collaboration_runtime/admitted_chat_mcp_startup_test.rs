//! A chat its owner opened directly and admitted uses the coordination and workspace tools
//! of the shipping Host over plain HTTP. It names itself and sends no `Authorization` header,
//! because no MCP client of such a chat ever has one.

use std::sync::Arc;

use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_protocol::{COORDINATION_MCP_PATH, WORKSPACE_MCP_PATH};
use router_clock::ManualClock;
use serde_json::{Value, json};
use switchboard_central_link::DialAddress;

use super::interactive_admission_startup::{
    CLAUDE_CHAT, admission_socket_root, admit_over_operator_socket, admit_with_owner_approval,
    cadence, enroll, header_free_call, message, start_runtime, wake_to_self,
};

/// One call of every coordination and workspace family, made by `chat` to itself.
fn family_calls(
    chat: &str,
    machine: &workspace_ids::MachineId,
) -> Vec<(&'static str, &'static str, Value)> {
    let me = json!({"callerSessionId": chat});
    vec![
        (COORDINATION_MCP_PATH, "message_address", me.clone()),
        (
            COORDINATION_MCP_PATH,
            "message_send",
            serde_json::to_value(message(chat, chat, machine)).unwrap(),
        ),
        (COORDINATION_MCP_PATH, "message_inbox", me.clone()),
        (
            COORDINATION_MCP_PATH,
            "wake_send",
            serde_json::to_value(wake_to_self(chat, machine)).unwrap(),
        ),
        (COORDINATION_MCP_PATH, "wake_list", me.clone()),
        (COORDINATION_MCP_PATH, "schedule_list", me.clone()),
        (COORDINATION_MCP_PATH, "approval_list", me),
        (
            COORDINATION_MCP_PATH,
            "notice_cadence_set",
            serde_json::to_value(cadence(chat)).unwrap(),
        ),
        (
            WORKSPACE_MCP_PATH,
            "workspace_list",
            json!({"callerSessionId": chat, "includeArchived": false,
                "cursor": {"order": "oldestFirst", "position": null}, "limit": 20}),
        ),
    ]
}

/// The tool ran for the caller: neither the MCP layer nor the tool's own result refused it.
fn assert_worked(tool: &str, answer: &Value) {
    let text = answer.to_string();
    assert!(
        answer.get("result").is_some()
            && answer.pointer("/result/isError") != Some(&json!(true))
            && !text.contains(r#""refused""#),
        "{tool} without a header: {answer}"
    );
}

#[tokio::test]
async fn an_admitted_chat_uses_every_coordination_and_workspace_family_without_a_header() {
    // Arrange: a Claude Code terminal chat this Mac knows from its live peer record.
    let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    central.seat_owner_for_session_approvals().await.unwrap();
    let parent = admission_socket_root();
    let enrolled = Arc::new(enroll(&central, parent.path(), clock.clone()).await);
    let root = enrolled.root().to_owned();
    let machine = enrolled.address.machine_id.clone();
    let link = DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let peers = root.join("peers");
    std::fs::create_dir_all(&peers).unwrap();
    let pid = std::process::id();
    std::fs::write(
        peers.join(format!("{pid}.json")),
        json!({"pid": pid, "sessionId": CLAUDE_CHAT, "startedAt": 4_102_444_800_000_i64})
            .to_string(),
    )
    .unwrap();
    let runtime = start_runtime(&root, &enrolled, &link, clock.clone()).await;

    // While the owner has not decided, no call acts as the chat. (Its address and its inbox are
    // this Mac's own reads, which a chat known here may make before it is admitted.)
    let raised = admit_over_operator_socket(&root, &runtime, CLAUDE_CHAT, "claude", None).await;
    assert!(raised.pending_session_admission().is_some());
    for (path, tool, arguments) in family_calls(CLAUDE_CHAT, &machine)
        .into_iter()
        .filter(|(_, tool, _)| !matches!(*tool, "message_address" | "message_inbox"))
    {
        let answer = header_free_call(&runtime, path, tool, arguments).await;
        assert!(
            answer.to_string().contains("sessionNotAdmitted")
                || answer.to_string().contains("authenticationRequired"),
            "{tool} while the approval is open: {answer}"
        );
    }

    // Act: the owner approves, and the chat calls every family in the same process.
    admit_with_owner_approval(&central, &root, &runtime, CLAUDE_CHAT, "claude").await;

    // Assert
    for (path, tool, arguments) in family_calls(CLAUDE_CHAT, &machine) {
        let answer = header_free_call(&runtime, path, tool, arguments).await;
        assert_worked(tool, &answer);
        if tool == "workspace_list" {
            assert!(answer.to_string().contains(SESSION_WORKSPACE), "{answer}");
        }
        if tool == "message_address" {
            assert!(answer.to_string().contains(machine.as_str()), "{answer}");
        }
    }

    // A restarted Host knows the chat again before it serves anything.
    runtime.shutdown().await.unwrap();
    let runtime = start_runtime(&root, &enrolled, &link, clock.clone()).await;
    for (path, tool, arguments) in family_calls(CLAUDE_CHAT, &machine) {
        if matches!(tool, "message_address" | "wake_list" | "workspace_list") {
            let answer = header_free_call(&runtime, path, tool, arguments).await;
            assert_worked(tool, &answer);
        }
    }
    runtime.shutdown().await.unwrap();
    central.close().await.unwrap();
}
