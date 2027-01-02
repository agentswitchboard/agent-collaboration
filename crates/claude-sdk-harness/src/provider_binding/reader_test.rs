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
            prompt_result(key.clone(), &frame, false),
            DispatchResult::PromptFinished {
                authorization: key,
                outcome: WireOutcome::Confirmed(PromptCompletion {
                    turn_usage: None,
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
        } = prompt_result(key.clone(), &frame, false)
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
            prompt_result(key.clone(), &frame, false),
            DispatchResult::PromptFinished {
                authorization: key,
                outcome: WireOutcome::Unknown,
            }
        );
    }
}

#[test]
fn authentication_and_quota_failures_after_work_do_not_promise_safe_retry() {
    use super::{Notice, Notification, observed_work};
    use ProviderWireFailureKind::{AuthenticationRequired, QuotaExhausted, Rejected};
    let tool = Notification {
        method: Notice::Assistant,
        params: json!({"message":{"model":"haiku","content":[{"type":"tool_use","name":"Write"}]}}),
    };
    let synthetic = Notification {
        method: Notice::Assistant,
        params: json!({"message":{"model":"<synthetic>","content":[{"type":"text","text":"Sign in required"}]}}),
    };
    assert!(!observed_work(&synthetic));
    assert!(observed_work(&tool));
    for (status, kind) in [(401, AuthenticationRequired), (429, QuotaExhausted)] {
        let data = json!({"is_error":true,"terminal_reason":"api_error","api_error_status":status,"errors":["Claude refused the request"]});
        for (note, expected) in [(&synthetic, kind), (&tool, Rejected)] {
            let DispatchResult::PromptFailed { failure, .. } =
                prompt_result(authorization(), &data, observed_work(note))
            else {
                panic!("missing failure for {status}")
            };
            assert_eq!(failure.kind, expected);
            assert_eq!(failure.definitely_no_effect(), expected != Rejected);
        }
    }
}

#[test]
fn only_foreground_work_is_evidence_for_the_current_prompt() {
    use super::{Notice, Notification, observed_work};
    for (method, params, expected) in [
        (
            Notice::User,
            json!({"message":{"content":[{"type":"tool_result"}]}}),
            true,
        ),
        (
            Notice::User,
            json!({"message":{"content":[{"type":"text","text":"echo"}]}}),
            false,
        ),
        (
            Notice::Assistant,
            json!({"message":{"content":[{"type":"text","text":"answer"}]}}),
            true,
        ),
        (
            Notice::Assistant,
            json!({"parent_tool_use_id":"task","message":{"content":[{"type":"text","text":"other"}]}}),
            false,
        ),
        (
            Notice::Partial,
            json!({"event":{"delta":{"type":"text_delta","text":"answer"}}}),
            true,
        ),
        (Notice::Task, json!({"subtype":"task_notification"}), false),
    ] {
        assert_eq!(
            observed_work(&Notification { method, params }),
            expected,
            "{method:?}"
        );
    }
}

#[test]
fn late_or_background_events_cannot_credit_an_unrelated_prompt() {
    let current = json!(uuid::Uuid::now_v7());
    let prior = json!(uuid::Uuid::now_v7());
    for (event, expected) in [
        (json!({"user_message_uuid": prior}), false),
        (json!({"user_message_uuids": [prior]}), false),
        (json!({"user_message_uuids": [prior, current]}), true),
        (json!({"user_message_uuids": "invalid"}), false),
        (json!({"origin":{"kind":"task-notification"}}), false),
        (json!({"origin":{"kind":"human"}}), true),
        (json!({}), true),
    ] {
        assert_eq!(super::credits_prompt(&event, &current), expected, "{event}");
    }
}

#[test]
fn claude_result_preserves_cache_reads_and_cache_creation_separately() {
    let frame = json!({"is_error":false,"stop_reason":"end_turn","result":"done",
        "usage":{"input_tokens":4,"cache_read_input_tokens":80,
                 "cache_creation_input_tokens":16,"output_tokens":2}});
    let DispatchResult::PromptFinished {
        outcome: WireOutcome::Confirmed(reply),
        ..
    } = prompt_result(authorization(), &frame, false)
    else {
        panic!("expected confirmed Claude result");
    };
    assert_eq!(
        reply.turn_usage.as_deref().copied(),
        Some(switchboard_harness_contracts::TurnTokenUsage {
            input_tokens: Some(4),
            cached_read_tokens: Some(80),
            cache_write_tokens: Some(16),
            output_tokens: Some(2),
        })
    );
}
