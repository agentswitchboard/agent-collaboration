#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use serde_json::json;

#[tokio::test]
async fn rejects_malformed_caller_and_arguments_as_typed_results_without_echoing_text() {
    let server = CollaborationMcpServer::catalog_only();
    for (input, refusal) in [
        (
            json!({"callerSessionId":42,"text":"private schedule text"}),
            "invalidCaller",
        ),
        (
            json!({"callerSessionId":"agent","text":"private schedule text"}),
            "invalidArguments",
        ),
    ] {
        let decoded =
            serde_json::from_value::<DecodedScheduleInput<ScheduleCreateArguments>>(input).unwrap();
        let result = server.schedule_create(Parameters(decoded)).await;
        assert_eq!(result.is_error, Some(false));
        assert_eq!(
            result.structured_content,
            Some(json!({"kind":"refused","value":{"kind":refusal}}))
        );
        assert!(
            !serde_json::to_string(&result.content)
                .unwrap()
                .contains("private schedule text")
        );
    }
}

#[tokio::test]
async fn schedule_link_unavailability_is_a_typed_structured_tool_error() {
    let server = CollaborationMcpServer::catalog_only();
    let input = serde_json::from_value(json!({"callerSessionId":"agent"})).unwrap();
    let result = server.schedule_list(Parameters(input)).await;
    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        result.structured_content,
        Some(json!({"kind":"refused","value":{"kind":"noCentralLink"}}))
    );
}

#[test]
fn schedule_central_busy_is_a_structured_tool_error() {
    let refusal = ScheduleToolResult::Refused(ScheduleToolRefusal::CentralBusy);
    let result = schedule_result(&refusal, schedule_answer_text(&refusal));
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
#[test]
fn schedule_queue_and_registration_errors_retain_their_codes() {
    for (reason, code) in [
        (ScheduleToolRefusal::WaitLineDeadline, "waitLineDeadline"),
        (ScheduleToolRefusal::LinkChanged, "linkChanged"),
        (ScheduleToolRefusal::RunRetired, "runRetired"),
    ] {
        let refusal = ScheduleToolResult::<ScheduleAnswer>::Refused(reason);
        let result = schedule_result(&refusal, schedule_answer_text(&refusal));
        assert_eq!(result.is_error, Some(true));
        assert_eq!(
            result.structured_content,
            Some(json!({"kind":"refused","value":{"kind":code}}))
        );
    }
}
