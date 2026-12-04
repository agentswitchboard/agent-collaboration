use super::cursor_answer;
use session_event_model::QuestionResponse;

#[test]
fn cursor_decline_cancel_and_empty_answer_remain_distinct() {
    assert_eq!(
        cursor_answer(QuestionResponse::Declined, &[]),
        serde_json::json!({"outcome":{"outcome":"skipped"}})
    );
    assert_eq!(
        cursor_answer(QuestionResponse::Cancelled, &[]),
        serde_json::json!({"outcome":{"outcome":"cancelled"}})
    );
    assert_eq!(
        cursor_answer(
            QuestionResponse::Answered {
                content: Default::default()
            },
            &[]
        ),
        serde_json::json!({"outcome":{"outcome":"skipped"}})
    );
}
