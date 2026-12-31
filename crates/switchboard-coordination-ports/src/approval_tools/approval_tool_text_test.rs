use serde_json::json;

use super::super::{
    APPROVAL_TOOLS, ApprovalLostAnswer, ApprovalToolRefusal, ApprovalToolResult,
    DecideApprovalAsSessionReply, ListApprovalsForSessionReply, PassOnApprovalReply,
    ReadApprovalForSessionReply,
};
use super::{approval_decide_text, approval_list_text, approval_pass_on_text, approval_read_text};

const REQUEST: &str = "019f0000-0000-7000-8000-000000000001";
const SESSION: &str = "019f0000-0000-7000-8000-000000000004";

#[test]
fn a_page_says_where_to_continue_and_where_it_ends() {
    let summary = json!({
        "requestId": REQUEST, "sessionId": SESSION, "kind": "providerApproval", "state": {"kind": "waiting"},
        "raisedAt": "2026-12-05T10:00:00Z", "deadline": "2026-12-05T11:00:00Z"
    });
    let more: ListApprovalsForSessionReply =
        serde_json::from_value(json!({"kind": "page", "items": [summary], "next": REQUEST}))
            .unwrap();
    let last: ListApprovalsForSessionReply =
        serde_json::from_value(json!({"kind": "page", "items": [], "next": null})).unwrap();

    let more = approval_list_text(&ApprovalToolResult::Returned(more));
    let last = approval_list_text(&ApprovalToolResult::Returned(last));

    assert!(more.contains(REQUEST) && more.contains("waiting"), "{more}");
    assert!(more.contains(&format!("cursor {REQUEST}")), "{more}");
    assert!(last.ends_with("End of list."), "{last}");
}

#[test]
fn a_person_required_answer_points_to_pass_on() {
    let text = approval_decide_text(&ApprovalToolResult::Returned(
        DecideApprovalAsSessionReply::PersonRequired {},
    ));
    assert!(text.contains("approval_pass_on"), "{text}");
}

#[test]
fn a_pass_on_names_its_new_destination() {
    let to_parent: PassOnApprovalReply = serde_json::from_value(
        json!({"kind": "passedOn", "to": {"kind": "session", "sessionId": SESSION}}),
    )
    .unwrap();
    let text = approval_pass_on_text(&ApprovalToolResult::Returned(to_parent));
    assert!(text.contains(SESSION), "{text}");
}

#[test]
fn not_visible_never_says_whether_the_request_exists() {
    let read = approval_read_text(&ApprovalToolResult::Returned(
        ReadApprovalForSessionReply::NotVisible {},
    ));
    let decide = approval_decide_text(&ApprovalToolResult::Returned(
        DecideApprovalAsSessionReply::NotVisible {},
    ));
    assert_eq!(read, decide);
    assert!(!read.contains(REQUEST));
}

#[test]
fn every_refusal_and_description_stays_free_of_credentials() {
    // Arrange: every refusal the tools can print.
    let refusals = [
        ApprovalToolRefusal::InvalidArguments,
        ApprovalToolRefusal::InvalidCaller,
        ApprovalToolRefusal::AuthenticationRequired,
        ApprovalToolRefusal::NoCentralLink,
        ApprovalToolRefusal::SessionNotAdmitted,
        ApprovalToolRefusal::SessionProofNotAccepted,
        ApprovalToolRefusal::OperationIdUnavailable,
        ApprovalToolRefusal::UnexpectedReply,
        ApprovalToolRefusal::AnswerLost(ApprovalLostAnswer::Read {}),
        ApprovalToolRefusal::CentralBusy,
        ApprovalToolRefusal::WaitLineDeadline,
        ApprovalToolRefusal::LinkChanged,
        ApprovalToolRefusal::RunRetired,
        ApprovalToolRefusal::TransportUnavailable,
    ];

    // Act / Assert: nothing printed names a secret value; the refusals that need a token say
    // how to supply one without showing it.
    for refusal in refusals {
        let text = refusal.to_string();
        assert!(!text.is_empty());
        assert!(!text.to_lowercase().contains("secret:"), "{text}");
    }
    assert!(
        ApprovalToolRefusal::AuthenticationRequired
            .to_string()
            .contains("SWITCHBOARD_MCP_BEARER_TOKEN")
    );
    for (name, description) in APPROVAL_TOOLS {
        assert!(name.starts_with("approval_"));
        assert!(description.contains("bearer token"), "{name}");
    }
}
