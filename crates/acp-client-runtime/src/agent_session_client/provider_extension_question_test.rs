use super::extension_answer;
use crate::{ProviderQuestionExtension, test_behavior::TestQuestionExtension};
use session_event_model::QuestionResponse;

#[test]
fn declared_codec_selects_the_reply_for_each_ending() {
    assert_eq!(TestQuestionExtension.method(), "test/ask_question");
    for (response, expected) in [
        (QuestionResponse::Declined, serde_json::json!("declined")),
        (
            QuestionResponse::Cancelled,
            serde_json::json!({"outcome":{"outcome":"cancelled"}}),
        ),
        (
            QuestionResponse::Answered {
                content: Default::default(),
            },
            serde_json::json!([]),
        ),
    ] {
        assert_eq!(
            extension_answer(&TestQuestionExtension, response, &[]),
            expected
        );
    }
}
