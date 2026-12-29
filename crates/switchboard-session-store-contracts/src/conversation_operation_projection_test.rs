use super::conversation_operation_snapshot;
use crate::ProviderOperationRecord;
use collaboration_protocol::{
    OperationId, ProviderOperationEffect, ProviderOperationKind, ProviderOperationStage,
    ProviderPromptStopReason, ProviderReconciliationState,
};
use serde_json::json;

#[test]
fn operation_snapshot_preserves_public_fields_and_rejects_unrepresentable_times() {
    let endpoint = json!({
        "serviceId": "019abcde-f001-7a23-8b45-6789abcdef20",
        "endpointId": "claude-local"
    });
    let binding = json!({
        "kind": "externalProvider",
        "binding": {
            "endpoint": endpoint,
            "bindingId": "fixture-binding",
            "runtime": {
                "provider": "claudeCode",
                "runtimeName": "fixture-provider",
                "runtimeVersion": "2.4.1"
            },
            "transport": "stdioAcp",
            "generation": {
                "serviceEpoch": "019abcde-f001-7a23-8b45-6789abcdef21",
                "generation": 7
            },
            "capabilities": [{"name": "prompt", "status": "supported", "evidence": "advertised"}]
        }
    });
    let target = json!({"endpoint": endpoint, "sessionId": "fixture-session"});
    let id = "019abcde-f001-7a23-8b45-6789abcdef22";
    let terminal = ProviderOperationRecord {
        caller_central_session_id: None,
        turn_id: None,
        history_id: None,
        antigravity_account_id: Some("019abcde-f001-7a23-8b45-6789abcdef23".parse().unwrap()),
        operation_id: OperationId::try_from(id.to_owned()).unwrap(),
        operation_kind: ProviderOperationKind::ConversationPrompt,
        binding: serde_json::from_value(binding.clone()).unwrap(),
        target: Some(serde_json::from_value(target.clone()).unwrap()),
        stage: ProviderOperationStage::Terminal,
        effect: ProviderOperationEffect::Applied,
        reconciliation_state: ProviderReconciliationState::Confirmed,
        admitted_at_ms: 1_011,
        dispatched_at_ms: Some(1_022),
        terminal_at_ms: Some(1_033),
        terminal_stop_reason: Some(ProviderPromptStopReason::MaxTokens),
        updated_at_ms: 1_044,
    };
    let admitted = ProviderOperationRecord {
        caller_central_session_id: None,
        turn_id: None,
        history_id: None,
        antigravity_account_id: None,
        operation_kind: ProviderOperationKind::ConversationCreate,
        target: None,
        stage: ProviderOperationStage::Admitted,
        effect: ProviderOperationEffect::None,
        reconciliation_state: ProviderReconciliationState::Unresolved,
        dispatched_at_ms: None,
        terminal_at_ms: None,
        terminal_stop_reason: None,
        ..terminal.clone()
    };

    let complete = conversation_operation_snapshot(terminal.clone()).unwrap();
    let pending = conversation_operation_snapshot(admitted).unwrap();

    assert_eq!(
        serde_json::to_value(complete).unwrap(),
        json!({
            "operationId": id, "operation": "conversationPrompt", "binding": binding,
            "target": target, "stage": "terminal", "effect": "applied",
            "reconciliation": "confirmed", "terminalStopReason": "max_tokens",
            "admittedAt": "1970-01-01T00:00:01.011Z", "terminalAt": "1970-01-01T00:00:01.033Z"
        })
    );
    assert_eq!(
        serde_json::to_value(pending).unwrap(),
        json!({
            "operationId": id, "operation": "conversationCreate", "binding": binding,
            "stage": "admitted", "effect": "none", "reconciliation": "unresolved",
            "admittedAt": "1970-01-01T00:00:01.011Z"
        })
    );
    for invalid in [
        ProviderOperationRecord {
            admitted_at_ms: i64::MIN,
            ..terminal.clone()
        },
        ProviderOperationRecord {
            terminal_at_ms: Some(i64::MAX),
            ..terminal
        },
    ] {
        assert_eq!(
            conversation_operation_snapshot(invalid).unwrap_err(),
            "conversation operation timestamp is outside the supported range"
        );
    }
}
