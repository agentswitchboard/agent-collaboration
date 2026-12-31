use super::*;
use acp_client_runtime::ProviderBehavior;

#[test]
fn cursor_questions_keep_wire_ids_and_distinct_endings() {
    let extension = CursorAcpBehavior.question_extension().expect("declared");
    assert_eq!(extension.method(), "cursor/ask_question");
    assert!(
        extension
            .decode_request(&json!({"questions": []}))
            .is_none()
    );
    let request = extension
        .decode_request(&json!({
            "toolCallId":"tool","questions":[{"id":"q","prompt":"Which?",
                "options":[{"id":"choice","label":"A"}]}]
        }))
        .expect("valid question");
    assert_eq!(request.tool_call_id, "tool");
    assert!(!request.questions[0].allow_multiple);
    let codec = request.codec;
    assert_eq!(
        codec.encode_answered(&[("q".into(), vec!["choice".into()])]),
        json!({"outcome":{"outcome":"answered","answers":[{"questionId":"q","selectedOptionIds":["choice"]}]}})
    );
    let skipped = json!({"outcome":{"outcome":"skipped"}});
    assert_eq!(codec.encode_answered(&[]), skipped);
    assert_eq!(codec.encode_declined(), skipped);
    assert_eq!(
        codec.encode_cancelled(),
        json!({"outcome":{"outcome":"cancelled"}})
    );
}
