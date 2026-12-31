#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use serde_json::json;

#[tokio::test]
async fn rejects_malformed_caller_and_arguments_as_typed_results_without_echoing_text() {
    let server = CollaborationMcpServer::catalog_only();
    for (input, refusal) in [
        (
            json!({"callerSessionId":42,"text":"private wake text"}),
            "invalidCaller",
        ),
        (
            json!({"callerSessionId":"agent","text":"private wake text"}),
            "invalidArguments",
        ),
    ] {
        let decoded = serde_json::from_value::<DecodedWakeInput<WakeSendArguments>>(input).unwrap();
        let result = server.wake_send(Parameters(decoded)).await;
        assert_eq!(result.is_error, Some(false));
        assert_eq!(
            result.structured_content,
            Some(json!({"kind":"refused","value":{"kind":refusal}}))
        );
        assert!(
            !serde_json::to_string(&result.content)
                .unwrap()
                .contains("private wake text")
        );
    }
}

#[tokio::test]
async fn wake_link_unavailability_is_a_typed_structured_tool_error() {
    let server = CollaborationMcpServer::catalog_only();
    let input = serde_json::from_value(json!({"callerSessionId":"agent"})).unwrap();
    let result = server.wake_list(Parameters(input)).await;
    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        result.structured_content,
        Some(json!({"kind":"refused","value":{"kind":"noCentralLink"}}))
    );
}

#[test]
fn wake_central_busy_is_a_structured_tool_error() {
    let refusal = WakeToolResult::<WakeAnswer>::Refused(WakeToolRefusal::CentralBusy);
    let result = wake_result(&refusal, wake_answer_text(&refusal));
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

#[tokio::test]
async fn retired_delivery_tools_reject_invalid_ids_and_unknown_fields_before_admission() {
    let server = CollaborationMcpServer::catalog_only();
    for args in [
        json!({"deliveryId":"not-an-id"}),
        json!({"deliveryId":"019a0000-0000-7000-8000-000000000501","operationId":"bad"}),
        json!({"deliveryId":"019a0000-0000-7000-8000-000000000501","owner":true}),
    ] {
        let input = || Parameters(serde_json::from_value(args.clone()).unwrap());
        for result in [
            server.wake_retry_delivery(input()).await,
            server.wake_discard_delivery(input()).await,
        ] {
            assert_eq!(
                result.structured_content,
                Some(json!({"kind":"refused","value":{"kind":"invalidArguments"}}))
            );
        }
    }
}

#[test]
fn wake_queue_and_registration_errors_retain_their_codes() {
    for (reason, code) in [
        (WakeToolRefusal::WaitLineDeadline, "waitLineDeadline"),
        (WakeToolRefusal::LinkChanged, "linkChanged"),
        (WakeToolRefusal::RunRetired, "runRetired"),
    ] {
        let refusal = WakeToolResult::<WakeAnswer>::Refused(reason);
        let result = wake_result(&refusal, wake_answer_text(&refusal));
        assert_eq!(result.is_error, Some(true));
        assert_eq!(
            result.structured_content,
            Some(json!({"kind":"refused","value":{"kind":code}}))
        );
    }
}
