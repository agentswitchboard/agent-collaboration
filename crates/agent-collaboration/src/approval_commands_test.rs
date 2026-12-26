#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The approval CLI grammar decodes through the MCP argument types: an answer is exactly one
//! of an option, a question's answer or a decline; ids are checked UUIDv7s; and the Hop 1
//! gate's refusals keep their stage when they come back through the client.

use clap::Parser;
use collaboration_client::ClientError;
use collaboration_client::switchboard_coordination_ports::approval_tools::ApprovalToolRefusal;
use serde_json::json;

use super::approval_command_arguments::{ApprovalArguments, ApprovalCall};
use super::client_refusal;

const REQUEST: &str = "019f0000-0000-7000-8000-000000000001";
const OPERATION: &str = "019f0000-0000-7000-8000-000000000002";

fn prepare(words: &[&str]) -> Result<ApprovalCall, ApprovalToolRefusal> {
    let arguments =
        ApprovalArguments::try_parse_from(["agent-collaboration approval"].iter().chain(words))
            .map_err(|_| ApprovalToolRefusal::InvalidArguments)?;
    let caller = "provider/parent"
        .parse()
        .map_err(|_| ApprovalToolRefusal::InvalidCaller)?;
    arguments.operation.prepare(Some(caller))
}

#[test]
fn decide_takes_exactly_one_answer_and_widens_it_through_the_mcp_type() {
    // Arrange / Act
    let option = prepare(&["decide", REQUEST, "--option", "2"]);
    let declined = prepare(&["decide", REQUEST, "--decline-question"]);
    let question = prepare(&[
        "decide",
        REQUEST,
        "--question-json",
        r#"{"kind":"answered","fields":[{"fieldId":1,"value":{"kind":"boolean","value":true}}]}"#,
    ]);
    let none = prepare(&["decide", REQUEST]);
    let two = prepare(&["decide", REQUEST, "--option", "1", "--decline-question"]);

    // Assert
    let Ok(ApprovalCall::Decide(option)) = option else {
        panic!("expected a decide call");
    };
    assert_eq!(
        serde_json::to_value(&option.answer).unwrap(),
        json!({"kind": "approval", "optionId": 2})
    );
    assert_eq!(
        option.operation_id, None,
        "the client mints the id from its clock just before sending"
    );
    let Ok(ApprovalCall::Decide(declined)) = declined else {
        panic!("expected a decline");
    };
    assert_eq!(
        serde_json::to_value(&declined.answer).unwrap(),
        json!({"kind": "question", "answer": {"kind": "declined"}})
    );
    assert!(matches!(question, Ok(ApprovalCall::Decide(_))));
    assert!(none.is_err());
    assert!(two.is_err());
}

#[test]
fn ids_are_checked_uuidv7s_and_a_supplied_operation_id_is_kept() {
    let kept = prepare(&["pass-on", REQUEST, "--operation-id", OPERATION]);
    let Ok(ApprovalCall::PassOn(kept)) = kept else {
        panic!("expected a pass-on");
    };
    assert_eq!(kept.operation_id.unwrap().as_str(), OPERATION);
    assert_eq!(
        prepare(&["read", "not-a-uuid"]).err(),
        Some(ApprovalToolRefusal::InvalidArguments)
    );
    assert_eq!(
        prepare(&[
            "pass-on",
            REQUEST,
            "--operation-id",
            "00000000-0000-4000-8000-000000000001"
        ])
        .err(),
        Some(ApprovalToolRefusal::InvalidArguments),
        "a UUIDv4 operation id is refused"
    );
    assert!(matches!(
        prepare(&["list"]),
        Ok(ApprovalCall::List(list)) if list.cursor.is_none()
    ));
}

#[test]
fn the_hop_one_gate_keeps_its_stage_through_the_client() {
    let refused = ClientError::Rejected {
        code: -32050,
        data: Some(json!({"kind": "authenticationRequired", "stage": "authentication"})),
    };
    let mismatch = ClientError::Rejected {
        code: -32050,
        data: Some(json!({"kind": "callerMismatch", "stage": "authentication"})),
    };
    let revoked = ClientError::Protocol(
        "API refused the session bearer token; re-run `codex-router session admit`",
    );
    assert_eq!(
        client_refusal(&refused),
        ApprovalToolRefusal::AuthenticationRequired
    );
    assert_eq!(
        client_refusal(&revoked),
        ApprovalToolRefusal::AuthenticationRequired
    );
    assert_eq!(
        client_refusal(&mismatch),
        ApprovalToolRefusal::InvalidCaller
    );
    assert_eq!(
        client_refusal(&ClientError::Timeout),
        ApprovalToolRefusal::TransportUnavailable
    );
}

#[test]
fn approval_central_busy_prints_expected_text_json_and_exit_code() {
    let refusal = super::ApprovalToolResult::<()>::Refused(ApprovalToolRefusal::CentralBusy);
    assert_eq!(
        ApprovalToolRefusal::CentralBusy.to_string(),
        "Central is busy. Nothing was sent. Try again."
    );
    assert_eq!(
        serde_json::to_value(&refusal).unwrap(),
        json!({"kind": "refused", "value": {"kind": "centralBusy"}})
    );
    assert_eq!(
        super::report_refusal(ApprovalToolRefusal::CentralBusy, false, 3),
        3
    );
}
