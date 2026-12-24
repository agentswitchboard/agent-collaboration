//! Map a provider question to custody ordinals and map the answer back to its original IDs.
use super::{ReplyTranslationFault as Fault, translate_form::build_choice_options};
use crate::QuestionContent;
use approval_request_protocol::{
    Description, HolderEnding, Label, MAX_QUESTION_FIELDS, MultiChoiceSelection, QuestionAnswer,
    QuestionAnswerValue as Answer, QuestionField as Field, QuestionFieldId, QuestionFields,
    QuestionOffer,
};
use session_event_model::{QuestionAnswerValue, QuestionField, QuestionResponse};
use std::collections::{BTreeMap, BTreeSet};
use switchboard_approval_ports::{
    ProviderAskEnding, ProviderAskOffer, ReplyKind, UncarriableAsk, UncarriableShape,
};

pub struct QuestionReplyTable(Vec<(QuestionFieldId, QuestionField)>);

fn unsupported() -> UncarriableAsk {
    UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedShape)
}

fn limit(value: Option<usize>) -> Result<Option<u8>, UncarriableAsk> {
    value
        .map(u8::try_from)
        .transpose()
        .map_err(|_| UncarriableAsk::InvalidOffer(UncarriableShape::ConstrainedField))
}

pub fn translate_question_request(
    content: &QuestionContent,
) -> Result<(ProviderAskOffer, QuestionReplyTable), UncarriableAsk> {
    let prompt = Description::new(content.prompt.clone()).map_err(|_| unsupported())?;
    let mut seen = BTreeSet::new();
    let mut fields = Vec::new();
    let mut table = Vec::new();
    for (index, source) in content.fields.iter().enumerate() {
        if index >= MAX_QUESTION_FIELDS {
            return Err(unsupported());
        }
        let field_id = u8::try_from(index + 1)
            .ok()
            .and_then(|n| QuestionFieldId::new(n).ok())
            .ok_or_else(unsupported)?;
        let (id, label, description, required) = match source {
            QuestionField::Text {
                field_id,
                label,
                description,
                required,
            }
            | QuestionField::Boolean {
                field_id,
                label,
                description,
                required,
            }
            | QuestionField::SingleChoice {
                field_id,
                label,
                description,
                required,
                ..
            }
            | QuestionField::MultiChoice {
                field_id,
                label,
                description,
                required,
                ..
            } => (field_id, label, description, *required),
            QuestionField::Number { .. } => {
                return Err(UncarriableAsk::InvalidOffer(UncarriableShape::NumberField));
            }
        };
        if id.is_empty() || !seen.insert(id) {
            return Err(unsupported());
        }
        let label = Label::new(label.clone()).map_err(|_| unsupported())?;
        let description = description
            .clone()
            .map(Description::new)
            .transpose()
            .map_err(|_| unsupported())?;
        table.push((field_id.clone(), source.clone()));
        fields.push(match source {
            QuestionField::Text { .. } => Field::Text {
                field_id,
                label,
                description,
                required,
            },
            QuestionField::Boolean { .. } => Field::Boolean {
                field_id,
                label,
                description,
                required,
            },
            QuestionField::SingleChoice { options, .. } => {
                let (options, _) = build_choice_options(
                    options
                        .iter()
                        .map(|o| (o.option_id.as_str(), o.label.as_str())),
                )?;
                Field::SingleChoice {
                    field_id,
                    label,
                    description,
                    required,
                    options,
                }
            }
            QuestionField::MultiChoice {
                options, min, max, ..
            } => {
                let (options, _) = build_choice_options(
                    options
                        .iter()
                        .map(|o| (o.option_id.as_str(), o.label.as_str())),
                )?;
                let selection = MultiChoiceSelection::new(options, limit(*min)?, limit(*max)?)
                    .map_err(|_| {
                        UncarriableAsk::InvalidOffer(UncarriableShape::ConstrainedField)
                    })?;
                Field::MultiChoice {
                    field_id,
                    label,
                    description,
                    required,
                    selection,
                }
            }
            QuestionField::Number { .. } => {
                return Err(UncarriableAsk::InvalidOffer(UncarriableShape::NumberField));
            }
        });
    }
    let fields = QuestionFields::new(fields).map_err(|_| unsupported())?;
    Ok((
        ProviderAskOffer::ProviderQuestion {
            offer: QuestionOffer { prompt, fields },
        },
        QuestionReplyTable(table),
    ))
}

fn map_answer(field: &QuestionField, answer: Answer) -> Result<QuestionAnswerValue, Fault> {
    match (field, answer) {
        (QuestionField::Text { .. }, Answer::Text { value }) => {
            Ok(QuestionAnswerValue::Text(value))
        }
        (QuestionField::Boolean { .. }, Answer::Boolean { value }) => {
            Ok(QuestionAnswerValue::Boolean(value))
        }
        (
            QuestionField::SingleChoice { options, .. }
            | QuestionField::MultiChoice { options, .. },
            Answer::SelectedOptions {
                selected_option_ids,
            },
        ) => {
            let count = selected_option_ids.len();
            if matches!(field, QuestionField::SingleChoice { .. }) && count != 1
                || matches!(field,QuestionField::MultiChoice{min,max,..} if min.is_some_and(|v|count<v)||max.is_some_and(|v|count>v))
            {
                return Err(Fault::InvalidFieldValue);
            }
            let selected_option_ids = selected_option_ids
                .into_iter()
                .map(|id| {
                    usize::from(id.get())
                        .checked_sub(1)
                        .and_then(|i| options.get(i))
                        .map(|opt| opt.option_id.clone())
                        .ok_or(Fault::UnknownOptionOrdinal)
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(QuestionAnswerValue::SelectedOptions {
                selected_option_ids,
            })
        }
        _ => Err(Fault::InvalidFieldValue),
    }
}

pub fn translate_question_reply(
    table: &QuestionReplyTable,
    reply: ReplyKind,
) -> Result<QuestionResponse, Fault> {
    let fields = match reply {
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion { ending }) => match ending {
            HolderEnding::Decided {
                answer: QuestionAnswer::Answered { fields },
                ..
            } => fields,
            HolderEnding::Decided {
                answer: QuestionAnswer::Declined {},
                ..
            } => return Ok(QuestionResponse::Declined),
            HolderEnding::Cancelled { .. } | HolderEnding::TimedOut {} => {
                return Ok(QuestionResponse::Cancelled);
            }
        },
        ReplyKind::LocalRefusal(_) => return Ok(QuestionResponse::Cancelled),
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { .. }) => {
            return Err(Fault::WrongEndingKind);
        }
    };
    let mut by_field = BTreeMap::new();
    for entry in fields {
        if by_field.insert(entry.field_id, entry.value).is_some() {
            return Err(Fault::DuplicateFieldOrdinal);
        }
    }
    let mut content = BTreeMap::new();
    for (ordinal, field) in &table.0 {
        let (id, required) = match field {
            QuestionField::Text {
                field_id, required, ..
            }
            | QuestionField::Boolean {
                field_id, required, ..
            }
            | QuestionField::SingleChoice {
                field_id, required, ..
            }
            | QuestionField::MultiChoice {
                field_id, required, ..
            } => (field_id, *required),
            QuestionField::Number { .. } => return Err(Fault::InvalidFieldValue),
        };
        if let Some(value) = by_field.remove(ordinal) {
            content.insert(id.clone(), map_answer(field, value)?);
        } else if required {
            return Err(Fault::MissingRequiredField);
        }
    }
    if !by_field.is_empty() {
        return Err(Fault::UnknownFieldOrdinal);
    }
    Ok(QuestionResponse::Answered { content })
}

#[cfg(test)]
#[path = "translate_question_test.rs"]
mod tests;
