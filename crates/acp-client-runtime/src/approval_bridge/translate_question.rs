//! Lossless translation for Cursor `cursor/ask_question` asks and replies.

use std::collections::{BTreeMap, BTreeSet};

use approval_request_protocol::{
    ChoiceOption, ChoiceOptions, Description, HolderEnding, Label, MAX_OFFERED_OPTIONS,
    MAX_QUESTION_FIELDS, MultiChoiceSelection, OfferedOptionId, QuestionAnswer,
    QuestionAnswerValue, QuestionField, QuestionFieldId, QuestionFields, QuestionOffer,
};
use serde::Deserialize;
use serde_json::{Value, json};
use switchboard_approval_ports::{
    ProviderAskEnding, ProviderAskOffer, ReplyKind, UncarriableAsk, UncarriableShape,
};

use super::ReplyTranslationFault;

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

/// Per-wait ordered mapping from protocol ordinals back to Cursor question and option IDs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CursorQuestionReplyTable {
    questions: Vec<CursorQuestionMapping>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CursorQuestionMapping {
    field_id: QuestionFieldId,
    question_id: String,
    allow_multiple: bool,
    option_ids: Vec<String>,
}

/// Translates Cursor's `cursor/ask_question` payload losslessly into `ProviderAskOffer::ProviderQuestion`.
pub fn translate_cursor_question_request(
    cursor: &CursorAskQuestionWire,
) -> Result<(ProviderAskOffer, CursorQuestionReplyTable), UncarriableAsk> {
    let invalid = || UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedShape);
    if cursor.questions.is_empty() {
        return Err(UncarriableAsk::InvalidOffer(UncarriableShape::NoFields));
    }
    if cursor.questions.len() > MAX_QUESTION_FIELDS {
        return Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::TooManyFields {
                count: cursor.questions.len(),
                maximum: MAX_QUESTION_FIELDS,
            },
        ));
    }

    let prompt = Description::new(
        cursor
            .title
            .clone()
            .unwrap_or_else(|| "Answer questions".to_owned()),
    )
    .map_err(|_| invalid())?;

    let mut seen_questions = BTreeSet::new();
    let mut fields = Vec::with_capacity(cursor.questions.len());
    let mut mappings = Vec::with_capacity(cursor.questions.len());

    for (q_idx, question) in cursor.questions.iter().enumerate() {
        if question.id.is_empty() {
            return Err(UncarriableAsk::InvalidOffer(
                UncarriableShape::UnsupportedDetail {
                    detail: "a question has an empty id".to_owned(),
                },
            ));
        }
        if !seen_questions.insert(question.id.as_str()) {
            return Err(UncarriableAsk::InvalidOffer(
                UncarriableShape::UnsupportedDetail {
                    detail: format!("duplicate question id \"{}\"", question.id),
                },
            ));
        }
        if question.options.is_empty() {
            return Err(UncarriableAsk::InvalidOffer(UncarriableShape::NoOptions));
        }
        if question.options.len() > MAX_OFFERED_OPTIONS {
            return Err(UncarriableAsk::InvalidOffer(
                UncarriableShape::TooManyOptions {
                    count: question.options.len(),
                    maximum: MAX_OFFERED_OPTIONS,
                },
            ));
        }
        let field_id = u8::try_from(q_idx + 1)
            .ok()
            .and_then(|value| QuestionFieldId::new(value).ok())
            .ok_or_else(invalid)?;
        let label = Label::new(question.prompt.clone()).map_err(|_| invalid())?;

        let mut seen_options = BTreeSet::new();
        let mut choice_options = Vec::with_capacity(question.options.len());
        let mut option_ids = Vec::with_capacity(question.options.len());
        for (opt_idx, option) in question.options.iter().enumerate() {
            if option.id.is_empty() {
                return Err(UncarriableAsk::InvalidOffer(
                    UncarriableShape::UnsupportedDetail {
                        detail: "an option has an empty id".to_owned(),
                    },
                ));
            }
            if !seen_options.insert(option.id.as_str()) {
                return Err(UncarriableAsk::InvalidOffer(
                    UncarriableShape::UnsupportedDetail {
                        detail: format!("duplicate option id \"{}\"", option.id),
                    },
                ));
            }
            let option_id = u8::try_from(opt_idx + 1)
                .ok()
                .and_then(|value| OfferedOptionId::new(value).ok())
                .ok_or_else(invalid)?;
            let option_label = Label::new(option.label.clone()).map_err(|_| invalid())?;
            choice_options.push(ChoiceOption {
                option_id,
                label: option_label,
            });
            option_ids.push(option.id.clone());
        }
        let options = ChoiceOptions::new(choice_options).map_err(|_| invalid())?;
        let field = if question.allow_multiple {
            let selection =
                MultiChoiceSelection::new(options, None, None).map_err(|_| invalid())?;
            QuestionField::MultiChoice {
                field_id: field_id.clone(),
                label,
                description: None,
                required: true,
                selection,
            }
        } else {
            QuestionField::SingleChoice {
                field_id: field_id.clone(),
                label,
                description: None,
                required: true,
                options,
            }
        };
        fields.push(field);
        mappings.push(CursorQuestionMapping {
            field_id,
            question_id: question.id.clone(),
            allow_multiple: question.allow_multiple,
            option_ids,
        });
    }

    let fields = QuestionFields::new(fields).map_err(|_| invalid())?;
    let offer =
        QuestionOffer::new(prompt, fields).map_err(|too_large| UncarriableAsk::TooLarge {
            bytes: too_large.bytes,
            maximum: too_large.maximum,
        })?;
    Ok((
        ProviderAskOffer::ProviderQuestion { offer },
        CursorQuestionReplyTable {
            questions: mappings,
        },
    ))
}

/// Encodes a started custody reply back into Cursor's exact JSON response.
/// Any missing or unknown question/option ID is a hard fault, never a fallback.
pub fn encode_cursor_question_reply(
    table: &CursorQuestionReplyTable,
    reply: ReplyKind,
) -> Result<Value, ReplyTranslationFault> {
    match reply {
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion { ending }) => match ending {
            HolderEnding::Decided {
                answer: QuestionAnswer::Answered { fields },
                ..
            } => {
                let mut by_field = BTreeMap::new();
                for entry in fields {
                    if by_field.insert(entry.field_id, entry.value).is_some() {
                        return Err(ReplyTranslationFault::DuplicateFieldOrdinal);
                    }
                }
                let mut answers = Vec::with_capacity(table.questions.len());
                for question in &table.questions {
                    let Some(value) = by_field.remove(&question.field_id) else {
                        return Err(ReplyTranslationFault::MissingRequiredField);
                    };
                    let QuestionAnswerValue::SelectedOptions {
                        selected_option_ids,
                    } = value
                    else {
                        return Err(ReplyTranslationFault::InvalidFieldValue);
                    };
                    if !question.allow_multiple && selected_option_ids.len() != 1 {
                        return Err(ReplyTranslationFault::InvalidFieldValue);
                    }
                    let mut mapped_ids = Vec::with_capacity(selected_option_ids.len());
                    for option_id in selected_option_ids {
                        let idx = usize::from(option_id.get())
                            .checked_sub(1)
                            .ok_or(ReplyTranslationFault::UnknownOptionOrdinal)?;
                        let agent_opt = question
                            .option_ids
                            .get(idx)
                            .ok_or(ReplyTranslationFault::UnknownOptionOrdinal)?;
                        mapped_ids.push(agent_opt.clone());
                    }
                    answers.push(json!({
                        "questionId": question.question_id,
                        "selectedOptionIds": mapped_ids,
                    }));
                }
                if !by_field.is_empty() {
                    return Err(ReplyTranslationFault::UnknownFieldOrdinal);
                }
                Ok(json!({"outcome": {"outcome": "answered", "answers": answers}}))
            }
            HolderEnding::Decided {
                answer: QuestionAnswer::Declined {},
                ..
            } => Ok(json!({"outcome": {"outcome": "skipped"}})),
            HolderEnding::Cancelled { .. } | HolderEnding::TimedOut {} => {
                Ok(json!({"outcome": {"outcome": "cancelled"}}))
            }
        },
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { .. }) => {
            Err(ReplyTranslationFault::WrongEndingKind)
        }
        ReplyKind::LocalRefusal(_) => Ok(json!({"outcome": {"outcome": "cancelled"}})),
    }
}
