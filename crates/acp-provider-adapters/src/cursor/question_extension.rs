//! Cursor owns the method, parameter spelling and response envelopes.
use super::CursorAcpBehavior;
use acp_client_runtime::{
    ExtensionChoiceOption, ExtensionQuestionItem, ExtensionQuestionReplyCodec,
    ExtensionQuestionRequest, ProviderQuestionExtension,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CursorAskQuestionWire {
    tool_call_id: String,
    title: Option<String>,
    questions: Vec<CursorQuestionWire>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CursorQuestionWire {
    id: String,
    prompt: String,
    options: Vec<CursorChoiceWire>,
    #[serde(default)]
    allow_multiple: bool,
}

#[derive(Deserialize)]
struct CursorChoiceWire {
    id: String,
    label: String,
}

impl ProviderQuestionExtension for CursorAcpBehavior {
    fn method(&self) -> &'static str {
        "cursor/ask_question"
    }

    fn decode_request(&self, params: &Value) -> Option<ExtensionQuestionRequest> {
        let wire: CursorAskQuestionWire = serde_json::from_value(params.clone()).ok()?;
        Some(ExtensionQuestionRequest {
            tool_call_id: wire.tool_call_id,
            title: wire.title,
            questions: wire
                .questions
                .into_iter()
                .map(|q| ExtensionQuestionItem {
                    id: q.id,
                    prompt: q.prompt,
                    allow_multiple: q.allow_multiple,
                    options: q
                        .options
                        .into_iter()
                        .map(|o| ExtensionChoiceOption {
                            id: o.id,
                            label: o.label,
                        })
                        .collect(),
                })
                .collect(),
            codec: Arc::new(CursorQuestionReplyCodec),
        })
    }
}

struct CursorQuestionReplyCodec;

impl ExtensionQuestionReplyCodec for CursorQuestionReplyCodec {
    fn encode_answered(&self, answers: &[(String, Vec<String>)]) -> Value {
        if answers.is_empty() {
            return self.encode_declined();
        }
        let answers: Vec<_> = answers
            .iter()
            .map(|(id, selected)| {
                json!({
                    "questionId": id, "selectedOptionIds": selected
                })
            })
            .collect();
        json!({"outcome":{"outcome":"answered","answers":answers}})
    }

    fn encode_declined(&self) -> Value {
        json!({"outcome":{"outcome":"skipped"}})
    }

    fn encode_cancelled(&self) -> Value {
        json!({"outcome":{"outcome":"cancelled"}})
    }
}

#[cfg(test)]
#[path = "question_extension_test.rs"]
mod tests;
