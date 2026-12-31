//! Preserve question and option identity across approval custody.

use std::collections::{BTreeMap, BTreeSet};

use crate::{ExtensionQuestionReplyCodec, ExtensionQuestionRequest};
use approval_request_protocol::{
    ChoiceOption, ChoiceOptions, Description, HolderEnding, Label, MAX_OFFERED_OPTIONS,
    MAX_QUESTION_FIELDS, MultiChoiceSelection, OfferedOptionId, QuestionAnswer,
    QuestionAnswerValue, QuestionField, QuestionFieldId, QuestionFields, QuestionOffer,
};
use serde_json::Value;
use std::sync::Arc;
use switchboard_approval_ports::{
    ProviderAskEnding, ProviderAskOffer, ReplyKind, UncarriableAsk, UncarriableShape,
};

use super::ReplyTranslationFault;

/// The originating codec stays with the ordinals for this exact wait.
pub struct ExtensionQuestionReplyTable {
    codec: Arc<dyn ExtensionQuestionReplyCodec>,
    questions: Vec<ExtensionQuestionMapping>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ExtensionQuestionMapping {
    field_id: QuestionFieldId,
    question_id: String,
    allow_multiple: bool,
    option_ids: Vec<String>,
}

/// Validate the decoded fields before handing them to custody.
pub fn translate_extension_question_request(
    request: &ExtensionQuestionRequest,
) -> Result<(ProviderAskOffer, ExtensionQuestionReplyTable), UncarriableAsk> {
    let invalid = || UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedShape);
    if request.questions.is_empty() {
        return Err(UncarriableAsk::InvalidOffer(UncarriableShape::NoFields));
    }
    if request.questions.len() > MAX_QUESTION_FIELDS {
        return Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::TooManyFields {
                count: request.questions.len(),
                maximum: MAX_QUESTION_FIELDS,
            },
        ));
    }

    let prompt = Description::new(
        request
            .title
            .clone()
            .unwrap_or_else(|| "Answer questions".to_owned()),
    )
    .map_err(|_| invalid())?;

    let mut seen_questions = BTreeSet::new();
    let mut fields = Vec::with_capacity(request.questions.len());
    let mut mappings = Vec::with_capacity(request.questions.len());

    for (q_idx, question) in request.questions.iter().enumerate() {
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
        mappings.push(ExtensionQuestionMapping {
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
        ExtensionQuestionReplyTable {
            codec: Arc::clone(&request.codec),
            questions: mappings,
        },
    ))
}

/// Encodes a started custody reply back into the originating extension's response.
/// Any missing or unknown question/option ID is a hard fault, never a fallback.
pub fn encode_extension_question_reply(
    table: &ExtensionQuestionReplyTable,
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
                    answers.push((question.question_id.clone(), mapped_ids));
                }
                if !by_field.is_empty() {
                    return Err(ReplyTranslationFault::UnknownFieldOrdinal);
                }
                Ok(table.codec.encode_answered(&answers))
            }
            HolderEnding::Decided {
                answer: QuestionAnswer::Declined {},
                ..
            } => Ok(table.codec.encode_declined()),
            HolderEnding::Cancelled { .. } | HolderEnding::TimedOut {} => {
                Ok(table.codec.encode_cancelled())
            }
        },
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { .. }) => {
            Err(ReplyTranslationFault::WrongEndingKind)
        }
        ReplyKind::LocalRefusal(_) => Ok(table.codec.encode_cancelled()),
    }
}
