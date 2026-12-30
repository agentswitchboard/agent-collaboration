use super::{
    DispatchAuthorization, DispatchResult, PromptCompletion, StopReason, WireOutcome, prompt_result,
};
use serde_json::json;
use switchboard_harness_contracts::{
    AuthorizationTarget, InputId, OwnerIncarnation, ProviderWireFailureKind, SessionGeneration,
};

fn authorization() -> DispatchAuthorization {
    DispatchAuthorization {
        incarnation: OwnerIncarnation(uuid::Uuid::now_v7()),
        run: SessionGeneration::from_number(1),
        input_id: InputId::generate(),
        authorization_seq: 1,
        target: AuthorizationTarget::NewTurn,
    }
}

#[test]
fn terminal_results_confirm_the_stop_reason_even_when_the_sdk_reports_an_error() {
    for (fields, stop_reason) in [
        (
            json!({"terminal_reason":"aborted_streaming","stop_reason":null,"subtype":"error_during_execution","is_error":true}),
            StopReason::Cancelled,
        ),
        (
            json!({"terminal_reason":"aborted_tools","is_error":true}),
            StopReason::Cancelled,
        ),
        (
            json!({"stop_reason":"cancelled","is_error":true}),
            StopReason::Cancelled,
        ),
        (
            json!({"subtype":"error_max_turns","is_error":true}),
            StopReason::MaxTurnRequests,
        ),
        (
            json!({"stop_reason":"refusal","is_error":true}),
            StopReason::Refusal,
        ),
        (
            json!({"stop_reason":"max_tokens","is_error":false}),
            StopReason::MaxTokens,
        ),
        (
            json!({"stop_reason":"end_turn","is_error":false}),
            StopReason::EndTurn,
        ),
    ] {
        let key = authorization();
        let mut frame = fields;
        frame["result"] = json!("partial answer");
        assert_eq!(
            prompt_result(key.clone(), &frame),
            DispatchResult::PromptFinished {
                authorization: key,
                outcome: WireOutcome::Confirmed(PromptCompletion {
                    stop_reason,
                    local_cause: None,
                    response: "partial answer".into(),
                }),
            },
            "{frame}"
        );
    }
}

#[test]
fn coded_prompt_failures_preserve_whether_the_provider_guarantees_no_effect() {
    use ProviderWireFailureKind::{AuthenticationRequired, QuotaExhausted, Rejected};
    for (frame, kind, code, no_effect) in [
        (
            json!({"subtype":"success","is_error":true,"terminal_reason":"api_error","api_error_status":401}),
            AuthenticationRequired,
            -32001,
            true,
        ),
        (
            json!({"is_error":true,"terminal_reason":"authentication_failed"}),
            AuthenticationRequired,
            -32001,
            true,
        ),
        (
            json!({"is_error":true,"api_error_status":429}),
            QuotaExhausted,
            429,
            true,
        ),
        (
            json!({"is_error":true,"subtype":"error_during_execution","errors":["","query failed"]}),
            Rejected,
            -32000,
            false,
        ),
        (
            json!({"is_error":true,"terminal_reason":"api_error","result":"provider unavailable"}),
            Rejected,
            -32000,
            false,
        ),
    ] {
        let key = authorization();
        let DispatchResult::PromptFailed {
            authorization,
            failure,
        } = prompt_result(key.clone(), &frame)
        else {
            panic!("expected prompt failure for {frame}");
        };
        assert_eq!(authorization, key);
        assert_eq!(failure.kind, kind);
        assert_eq!(failure.code, code);
        assert_eq!(failure.definitely_no_effect(), no_effect);
        assert_eq!(failure.correlation_id.get_version_num(), 7);
    }
}

#[test]
fn orphaned_or_malformed_results_never_claim_a_confirmed_completion() {
    for frame in [
        json!({"is_error":true, "user_message_uuid":"orphan"}),
        json!({"is_error":true, "subtype":"error_during_execution", "errors":["  "]}),
        json!({"is_error":"false"}),
        json!({}),
    ] {
        let key = authorization();
        assert_eq!(
            prompt_result(key.clone(), &frame),
            DispatchResult::PromptFinished {
                authorization: key,
                outcome: WireOutcome::Unknown,
            }
        );
    }
}
