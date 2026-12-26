#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use serde_json::json;
use switchboard_coordination_ports::approval_tools::{
    ApprovalToolRefusal, ApprovalToolResult, approval_list_text,
};

use super::approval_result;

#[test]
fn approval_central_busy_is_a_structured_tool_error() {
    let refusal = ApprovalToolResult::<
        switchboard_coordination_ports::approval_tools::ListApprovalsForSessionReply,
    >::Refused(ApprovalToolRefusal::CentralBusy);
    let result = approval_result(&refusal, approval_list_text(&refusal));
    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        result.structured_content,
        Some(json!({"kind":"refused","value":{"kind":"centralBusy"}}))
    );
    assert!(
        serde_json::to_string(&result.content)
            .unwrap()
            .contains("Central is busy. Nothing was sent. Try again.")
    );
}
