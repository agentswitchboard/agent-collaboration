use super::{CallToolResult, RequestedSessionKind, SessionRef, create_reminder, with_reminder};
use serde_json::json;
#[test]
fn create_and_prompt_receipts_name_the_parent_only_for_delegates() {
    for (endpoint, name, duration) in [
        ("claude-local", "Claude", "5 minutes"),
        ("codex-local", "Codex", "5–10 minutes"),
        ("antigravity-local", "Antigravity", "5 minutes"),
        ("cursor-local", "Cursor", "short-lived"),
    ] {
        let parent: SessionRef = serde_json::from_value(json!({
            "endpoint": {"endpointId": endpoint, "serviceId": "019f0000-0000-7000-8000-000000000001"},
            "sessionId": "parent"
        })).unwrap();
        for kind in [
            "created",
            "completed",
            "running",
            "pending",
            "queued",
            "prompt",
        ] {
            let value = json!({"kind":kind,"target":"child"});
            let receipt = || CallToolResult::structured(value.clone());
            let result = with_reminder(
                receipt(),
                create_reminder(Some(&parent), Some(RequestedSessionKind::Delegate)),
            );
            assert_eq!(result.structured_content.as_ref(), Some(&value));
            let text = serde_json::to_string(&result.content).unwrap();
            assert!(
                text.contains("wakeReminder") && text.contains(name) && text.contains(duration)
            );
            for omitted in [
                create_reminder(None, None),
                create_reminder(Some(&parent), Some(RequestedSessionKind::Ordinary)),
            ] {
                assert_eq!(with_reminder(receipt(), omitted).content, receipt().content);
            }
        }
    }
}

#[test]
fn typed_create_and_prompt_results_keep_their_structured_contract() {
    use super::super::{
        ConversationCreateOutcome, ConversationOperationResult, conversation_create_tool_result,
        conversation_prompt_tool_result,
    };
    let parent: SessionRef = serde_json::from_value(json!({
        "endpoint":{"endpointId":"claude-local","serviceId":"019f0000-0000-7000-8000-000000000001"},
        "sessionId":"parent"
    }))
    .unwrap();
    let mut target = parent.clone();
    target.session_id = "child".to_owned().try_into().unwrap();
    let operation_id: collaboration_protocol::OperationId =
        serde_json::from_value(json!("019f0000-0000-7000-8000-000000000002")).unwrap();
    let created = ConversationCreateOutcome::Created {
        operation_id: operation_id.clone(),
        target: target.clone(),
        effective_settings: None,
        permission_differences: vec![],
    };
    let prompt = ConversationOperationResult::Pending {
        operation_id: operation_id.clone(),
        target,
    };
    for receipt in [
        conversation_create_tool_result(Ok(created), operation_id.clone()),
        conversation_prompt_tool_result(Ok(prompt), Some(operation_id)),
    ] {
        let original = receipt.structured_content.clone();
        let result = with_reminder(receipt, create_reminder(Some(&parent), None));
        assert_eq!(result.structured_content, original);
        assert!(
            serde_json::to_string(&result.content)
                .unwrap()
                .contains("wakeReminder")
        );
    }
}
