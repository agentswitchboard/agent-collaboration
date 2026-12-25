//! Lossless translation for Cursor `cursor/ask_question` asks and replies.

use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
/// Wire parameters of Cursor's `cursor/ask_question` request.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorAskQuestionWire {
    pub tool_call_id: String,
    pub title: Option<String>,
    pub questions: Vec<CursorQuestionWire>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorQuestionWire {
    pub id: String,
    pub prompt: String,
    pub options: Vec<CursorChoiceWire>,
    #[serde(default)]
    pub allow_multiple: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CursorChoiceWire {
    pub id: String,
    pub label: String,
}

use acp_client_runtime::{ExtensionQuestion, ProviderQuestionExtension, QuestionReplyEncoder};
use session_event_model::QuestionResponse;

impl ProviderQuestionExtension for crate::CursorAcpBehavior {
    fn method(&self) -> &'static str {
        "cursor/ask_question"
    }
    fn decode_request(&self, params: &Value) -> Option<ExtensionQuestion> {
        let cursor: CursorAskQuestionWire = serde_json::from_value(params.clone()).ok()?;
        let order = cursor.questions.iter().map(|q| q.id.clone()).collect();
        let fields = cursor
            .questions
            .into_iter()
            .map(|question| {
                let options = question
                    .options
                    .into_iter()
                    .map(|option| session_event_model::ChoiceOption {
                        option_id: option.id,
                        label: option.label,
                    })
                    .collect();
                if question.allow_multiple {
                    session_event_model::QuestionField::MultiChoice {
                        field_id: question.id,
                        label: question.prompt,
                        description: None,
                        required: true,
                        options,
                        min: None,
                        max: None,
                    }
                } else {
                    session_event_model::QuestionField::SingleChoice {
                        field_id: question.id,
                        label: question.prompt,
                        description: None,
                        required: true,
                        options,
                    }
                }
            })
            .collect();

        let request = session_event_model::QuestionFields::new(fields)
            .ok()
            .map(|fields| acp_client_runtime::QuestionContent {
                prompt: cursor
                    .title
                    .unwrap_or_else(|| "Answer questions".to_owned()),
                fields,
            });
        Some(ExtensionQuestion {
            tool_call_id: cursor.tool_call_id,
            request,
            encoder: Arc::new(CursorQuestionReplyTable(order)),
        })
    }
}
struct CursorQuestionReplyTable(Vec<String>);
impl QuestionReplyEncoder for CursorQuestionReplyTable {
    fn encode(&self, response: QuestionResponse) -> Value {
        cursor_answer(response, &self.0)
    }
}
fn cursor_answer(response: QuestionResponse, field_order: &[String]) -> Value {
    match response {
        QuestionResponse::Answered { content } if content.is_empty() => {
            json!({"outcome":{"outcome":"skipped"}})
        }
        QuestionResponse::Answered { content } => {
            let answers = answers_in_field_order(content, field_order);
            json!({"outcome":{"outcome":"answered","answers":answers}})
        }
        QuestionResponse::Declined => json!({"outcome":{"outcome":"skipped"}}),
        QuestionResponse::Cancelled => json!({"outcome":{"outcome":"cancelled"}}),
    }
}

fn answers_in_field_order(
    mut content: BTreeMap<String, session_event_model::QuestionAnswerValue>,
    field_order: &[String],
) -> Vec<Value> {
    field_order
        .iter()
        .filter_map(|field_id| {
            let session_event_model::QuestionAnswerValue::SelectedOptions {
                selected_option_ids,
            } = content.remove(field_id)?
            else {
                return None;
            };
            Some(json!({"questionId":field_id,"selectedOptionIds":selected_option_ids}))
        })
        .collect()
}

#[cfg(test)]
#[path = "cursor_question_extension_test.rs"]
mod tests;
