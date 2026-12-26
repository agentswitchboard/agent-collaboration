#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use serde_json::json;
use switchboard_coordination_ports::keep_warm_tools::{
    KeepWarmListOutput, KeepWarmToolRefusal, KeepWarmToolResult, keep_warm_list_text,
};

use super::keep_warm_result;

#[test]
fn keep_warm_central_busy_is_a_structured_tool_error() {
    let refusal =
        KeepWarmToolResult::<KeepWarmListOutput>::Refused(KeepWarmToolRefusal::CentralBusy {});
    let result = keep_warm_result(&refusal, keep_warm_list_text(&refusal));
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
