//! Real-Central proof that a Claude Bash permission request naming a command
//! longer than the legacy approval title limit reaches the person's approvals
//! whole, without clipping.

use approval_request_protocol::{
    Answer, ApprovalDecideReply, ApprovalReadReply, OfferedOptionId, TITLE_MAX_CHARACTERS,
    ToolInput,
};
use central_person_link_client::approvals::ApprovalDecisionOutcome;
use serde_json::json;
use workspace_ids::RequestId;

use super::fixture::{AGENT_SESSION, JoinedApprovalStack};

#[tokio::test]
async fn a_bash_command_longer_than_an_approval_title_reaches_central_whole() {
    let mut stack = JoinedApprovalStack::start().await;
    let _central_session = stack.register_session_with_central(AGENT_SESSION).await;
    let _lease = stack
        .client
        .owner_approval_bindings()
        .install(AGENT_SESSION.to_owned(), stack.run, stack.turn, 1)
        .expect("turn lease");
    // claude-agent-acp names the whole Bash command as the tool title.
    let command = format!(
        "cd /work/repo && env -u CC -u CXX cargo metadata --offline --format-version 1 --no-deps {}",
        "--manifest-path crates/example/Cargo.toml ".repeat(6)
    );
    assert!(command.chars().count() > TITLE_MAX_CHARACTERS);
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": AGENT_SESSION,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tool-long-1",
                    "title": command,
                    "kind": "execute",
                    "status": "pending"
                }
            }
        }))
        .await;
    stack.agent.sync().await;

    let mut person = stack.signin.client();
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "id": 4001,
            "method": "session/request_permission",
            "params": {
                "sessionId": AGENT_SESSION,
                "toolCall": {
                    "toolCallId": "tool-long-1",
                    "title": command,
                    "kind": "execute",
                    "rawInput": {"command": command}
                },
                "options": [
                    {"optionId": "allow-long", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "reject-long", "name": "Reject once", "kind": "reject_once"}
                ]
            }
        }))
        .await;

    // The ask waits at Central; it was not refused locally as uncarriable.
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let request_id = waiting[0].request_id.clone();
    let ApprovalReadReply::Request { view } = person
        .read_approval(request_id.clone())
        .await
        .expect("read approval")
    else {
        panic!("Central returned no approval view");
    };
    let offer = view
        .provider_tool_request_offer()
        .expect("Central returned a whole tool request offer");
    assert_eq!(offer.title(), command);
    assert_eq!(
        offer.input(),
        &ToolInput::Reported {
            json: serde_json::to_string(&json!({"command": command})).unwrap(),
        }
    );

    // The person's answer still reaches the agent as its exact option.
    let operation: RequestId = "019f0000-0000-7000-8000-00000000e401".parse().unwrap();
    let outcome = person
        .decide_approval(
            request_id.clone(),
            operation,
            Answer::Approval {
                option_id: OfferedOptionId::new(1).unwrap(),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        ApprovalDecisionOutcome::Reply(ApprovalDecideReply::SavedDecision { .. })
    ));
    assert_eq!(
        stack.agent.read().await,
        json!({"jsonrpc":"2.0","id":4001,"result":{"outcome":{"outcome":"selected","optionId":"allow-long"}}})
    );
    JoinedApprovalStack::wait_approval_received_by_holder(&mut person, &request_id).await;

    drop(person);
    stack.close().await;
}
