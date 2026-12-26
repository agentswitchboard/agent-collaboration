#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use collaboration_client::switchboard_coordination_ports::keep_warm_tools::{
    KeepWarmSetOutput, KeepWarmToolRefusal, KeepWarmToolResult, keep_warm_set_text,
};

use super::report_refusal;

#[test]
fn keep_warm_central_busy_prints_expected_text_json_and_exit_code() {
    let refusal =
        KeepWarmToolResult::<KeepWarmSetOutput>::Refused(KeepWarmToolRefusal::CentralBusy {});
    assert_eq!(
        keep_warm_set_text(&refusal),
        "Central is busy. Nothing was sent. Try again."
    );
    assert_eq!(
        serde_json::to_value(&refusal).unwrap(),
        serde_json::json!({"kind": "refused", "value": {"kind": "centralBusy"}})
    );
    assert_eq!(
        report_refusal(KeepWarmToolRefusal::CentralBusy {}, false, 3),
        3
    );
}
