//! Strict lossless translation for ACP session form elicitations (`elicitation/create`).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use agent_client_protocol::schema::v1::{
    CreateElicitationRequest, ElicitationMode, ElicitationPropertySchema, ElicitationScope,
    MultiSelectItems,
};
use approval_request_protocol::{
    ChoiceOption, ChoiceOptions, Description, HolderEnding, Label, MAX_OFFERED_OPTIONS,
    MAX_QUESTION_FIELDS, MultiChoiceSelection, OfferedOptionId, QuestionAnswer,
    QuestionAnswerValue, QuestionField, QuestionFieldId, QuestionFields, QuestionOffer,
};
use serde_json::{Map, Value, json};
use switchboard_approval_ports::{
    ProviderAskEnding, ProviderAskOffer, ReplyKind, UncarriableAsk, UncarriableShape,
};

use super::ReplyTranslationFault;

/// Per-wait ordered mapping from protocol ordinals back to ACP form property names and option values.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FormReplyTable {
    fields: Vec<FormFieldMapping>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FormFieldMapping {
    field_id: QuestionFieldId,
    property_name: String,
    required: bool,
    kind: FormFieldKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum FormFieldKind {
    Text,
    Boolean,
    SingleChoice {
        option_values: Vec<String>,
    },
    MultiChoice {
        option_values: Vec<String>,
        min: usize,
        max: usize,
    },
}

/// Validates and translates an ACP session form elicitation losslessly.
/// Refuses non-session forms, any Number/Integer field, and any field with an uncarriable constraint.
pub fn translate_form_request(
    request: &CreateElicitationRequest,
) -> Result<(String, ProviderAskOffer, FormReplyTable), UncarriableAsk> {
    let unsupported = || UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedShape);
    let ElicitationScope::Session(scope) = request.scope() else {
        return Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::NonSessionForm,
        ));
    };
    let ElicitationMode::Form(form) = &request.mode else {
        return Err(unsupported());
    };
    let mut prompt_text = request.message.clone();
    for extra in [
        form.requested_schema.title.as_deref(),
        form.requested_schema.description.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let trimmed = extra.trim();
        if !trimmed.is_empty() && !prompt_text.contains(trimmed) {
            if !prompt_text.is_empty() {
                prompt_text.push('\n');
            }
            prompt_text.push_str(trimmed);
        }
    }
    let prompt = Description::new(prompt_text).map_err(|_| unsupported())?;
    let properties = &form.requested_schema.properties;
    if properties.is_empty() || properties.len() > MAX_QUESTION_FIELDS {
        return Err(unsupported());
    }
    let required: HashSet<&str> = form
        .requested_schema
        .required
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(String::as_str)
        .collect();
    if required.iter().any(|name| !properties.contains_key(*name)) {
        return Err(unsupported());
    }

    let mut fields = Vec::with_capacity(properties.len());
    let mut mappings = Vec::with_capacity(properties.len());

    for (index, (name, schema)) in properties.iter().enumerate() {
        let field_id = u8::try_from(index + 1)
            .ok()
            .and_then(|value| QuestionFieldId::new(value).ok())
            .ok_or_else(unsupported)?;
        let is_required = required.contains(name.as_str());

        let (field, kind) = match schema {
            ElicitationPropertySchema::Number(_) | ElicitationPropertySchema::Integer(_) => {
                return Err(UncarriableAsk::InvalidOffer(UncarriableShape::NumberField));
            }
            ElicitationPropertySchema::String(string_schema) => {
                if string_schema.min_length.is_some()
                    || string_schema.max_length.is_some()
                    || string_schema.pattern.is_some()
                    || string_schema.format.is_some()
                {
                    return Err(UncarriableAsk::InvalidOffer(
                        UncarriableShape::ConstrainedField,
                    ));
                }
                if string_schema.one_of.is_some() && string_schema.enum_values.is_some() {
                    return Err(unsupported());
                }
                let label = Label::new(string_schema.title.clone().unwrap_or_else(|| name.clone()))
                    .map_err(|_| unsupported())?;
                let description = string_schema
                    .description
                    .clone()
                    .map(Description::new)
                    .transpose()
                    .map_err(|_| unsupported())?;
                if let Some(titled) = &string_schema.one_of {
                    let (options, option_values) =
                        build_choice_options(titled.iter().map(|opt| {
                            (
                                opt.value.as_str(),
                                opt.title.as_str(),
                                opt.description.as_deref(),
                            )
                        }))?;
                    (
                        QuestionField::SingleChoice {
                            field_id: field_id.clone(),
                            label,
                            description,
                            required: is_required,
                            options,
                        },
                        FormFieldKind::SingleChoice { option_values },
                    )
                } else if let Some(values) = &string_schema.enum_values {
                    let (options, option_values) = build_choice_options(
                        values.iter().map(|v| (v.as_str(), v.as_str(), None)),
                    )?;
                    (
                        QuestionField::SingleChoice {
                            field_id: field_id.clone(),
                            label,
                            description,
                            required: is_required,
                            options,
                        },
                        FormFieldKind::SingleChoice { option_values },
                    )
                } else {
                    (
                        QuestionField::Text {
                            field_id: field_id.clone(),
                            label,
                            description,
                            required: is_required,
                        },
                        FormFieldKind::Text,
                    )
                }
            }
            ElicitationPropertySchema::Boolean(bool_schema) => {
                let label = Label::new(bool_schema.title.clone().unwrap_or_else(|| name.clone()))
                    .map_err(|_| unsupported())?;
                let description = bool_schema
                    .description
                    .clone()
                    .map(Description::new)
                    .transpose()
                    .map_err(|_| unsupported())?;
                (
                    QuestionField::Boolean {
                        field_id: field_id.clone(),
                        label,
                        description,
                        required: is_required,
                    },
                    FormFieldKind::Boolean,
                )
            }
            ElicitationPropertySchema::Array(array_schema) => {
                let label = Label::new(array_schema.title.clone().unwrap_or_else(|| name.clone()))
                    .map_err(|_| unsupported())?;
                let description = array_schema
                    .description
                    .clone()
                    .map(Description::new)
                    .transpose()
                    .map_err(|_| unsupported())?;
                let (options, option_values) = match &array_schema.items {
                    MultiSelectItems::String(items) => build_choice_options(
                        items.values.iter().map(|v| (v.as_str(), v.as_str(), None)),
                    )?,
                    MultiSelectItems::Titled(items) => {
                        build_choice_options(items.options.iter().map(|opt| {
                            (
                                opt.value.as_str(),
                                opt.title.as_str(),
                                opt.description.as_deref(),
                            )
                        }))?
                    }
                    _ => return Err(unsupported()),
                };
                let min = array_schema
                    .min_items
                    .map(|value| {
                        u8::try_from(value).map_err(|_| {
                            UncarriableAsk::InvalidOffer(UncarriableShape::ConstrainedField)
                        })
                    })
                    .transpose()?;
                let max = array_schema
                    .max_items
                    .map(|value| {
                        u8::try_from(value).map_err(|_| {
                            UncarriableAsk::InvalidOffer(UncarriableShape::ConstrainedField)
                        })
                    })
                    .transpose()?;
                let selection = MultiChoiceSelection::new(options, min, max).map_err(|_| {
                    UncarriableAsk::InvalidOffer(UncarriableShape::ConstrainedField)
                })?;
                let bounds = selection.counts();
                let (min_count, max_count) = (*bounds.start(), *bounds.end());
                (
                    QuestionField::MultiChoice {
                        field_id: field_id.clone(),
                        label,
                        description,
                        required: is_required,
                        selection,
                    },
                    FormFieldKind::MultiChoice {
                        option_values,
                        min: min_count,
                        max: max_count,
                    },
                )
            }
            _ => return Err(unsupported()),
        };

        fields.push(field);
        mappings.push(FormFieldMapping {
            field_id,
            property_name: name.clone(),
            required: is_required,
            kind,
        });
    }

    let fields = QuestionFields::new(fields).map_err(|_| unsupported())?;
    let offer =
        QuestionOffer::new(prompt, fields).map_err(|too_large| UncarriableAsk::TooLarge {
            bytes: too_large.bytes,
            maximum: too_large.maximum,
        })?;
    Ok((
        scope.session_id.0.to_string(),
        ProviderAskOffer::ProviderQuestion { offer },
        FormReplyTable { fields: mappings },
    ))
}

fn build_choice_options<'a>(
    entries: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>)>,
) -> Result<(ChoiceOptions, Vec<String>), UncarriableAsk> {
    let invalid = || UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedShape);
    let mut seen = BTreeSet::new();
    let mut options = Vec::new();
    let mut values = Vec::new();
    for (index, (value, title, description)) in entries.enumerate() {
        if index >= MAX_OFFERED_OPTIONS || !seen.insert(value) {
            return Err(invalid());
        }
        let option_id = u8::try_from(index + 1)
            .ok()
            .and_then(|ordinal| OfferedOptionId::new(ordinal).ok())
            .ok_or_else(invalid)?;
        let display = match description
            .map(str::trim)
            .filter(|desc| !desc.is_empty() && *desc != title.trim())
        {
            Some(desc) if title.trim().is_empty() => desc.to_owned(),
            Some(desc) => format!("{title} \u{2013} {desc}"),
            None => title.to_owned(),
        };
        let label = Label::new(display).map_err(|_| invalid())?;
        options.push(ChoiceOption { option_id, label });
        values.push(value.to_owned());
    }
    let options = ChoiceOptions::new(options).map_err(|_| invalid())?;
    Ok((options, values))
}

/// Encodes a started custody reply into ACP's `CreateElicitationResponse` JSON.
/// Crucially, an all-optional form answered with empty content writes `{"action":"accept","content":{}}`.
pub fn encode_form_reply(
    table: &FormReplyTable,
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
                let mut content = Map::new();
                for mapping in &table.fields {
                    let Some(value) = by_field.remove(&mapping.field_id) else {
                        if mapping.required {
                            return Err(ReplyTranslationFault::MissingRequiredField);
                        }
                        continue;
                    };
                    let encoded = match (&mapping.kind, value) {
                        (FormFieldKind::Text, QuestionAnswerValue::Text { value }) => {
                            Value::String(value)
                        }
                        (FormFieldKind::Boolean, QuestionAnswerValue::Boolean { value }) => {
                            Value::Bool(value)
                        }
                        (
                            FormFieldKind::SingleChoice { option_values },
                            QuestionAnswerValue::SelectedOptions {
                                selected_option_ids,
                            },
                        ) => {
                            if selected_option_ids.len() != 1 {
                                return Err(ReplyTranslationFault::InvalidFieldValue);
                            }
                            let first = selected_option_ids
                                .first()
                                .ok_or(ReplyTranslationFault::InvalidFieldValue)?;
                            let idx = usize::from(first.get())
                                .checked_sub(1)
                                .ok_or(ReplyTranslationFault::UnknownOptionOrdinal)?;
                            let raw = option_values
                                .get(idx)
                                .ok_or(ReplyTranslationFault::UnknownOptionOrdinal)?;
                            Value::String(raw.clone())
                        }
                        (
                            FormFieldKind::MultiChoice {
                                option_values,
                                min,
                                max,
                            },
                            QuestionAnswerValue::SelectedOptions {
                                selected_option_ids,
                            },
                        ) => {
                            if selected_option_ids.len() < *min || selected_option_ids.len() > *max
                            {
                                return Err(ReplyTranslationFault::InvalidFieldValue);
                            }
                            let mut selected = Vec::with_capacity(selected_option_ids.len());
                            for option_id in selected_option_ids {
                                let idx = usize::from(option_id.get())
                                    .checked_sub(1)
                                    .ok_or(ReplyTranslationFault::UnknownOptionOrdinal)?;
                                let raw = option_values
                                    .get(idx)
                                    .ok_or(ReplyTranslationFault::UnknownOptionOrdinal)?;
                                selected.push(Value::String(raw.clone()));
                            }
                            Value::Array(selected)
                        }
                        (
                            FormFieldKind::Text
                            | FormFieldKind::Boolean
                            | FormFieldKind::SingleChoice { .. }
                            | FormFieldKind::MultiChoice { .. },
                            QuestionAnswerValue::Text { .. }
                            | QuestionAnswerValue::Number { .. }
                            | QuestionAnswerValue::Boolean { .. }
                            | QuestionAnswerValue::SelectedOptions { .. },
                        ) => return Err(ReplyTranslationFault::InvalidFieldValue),
                    };
                    content.insert(mapping.property_name.clone(), encoded);
                }
                if !by_field.is_empty() {
                    return Err(ReplyTranslationFault::UnknownFieldOrdinal);
                }
                Ok(json!({"action": "accept", "content": content}))
            }
            HolderEnding::Decided {
                answer: QuestionAnswer::Declined {},
                ..
            } => Ok(json!({"action": "decline"})),
            HolderEnding::Cancelled { .. } | HolderEnding::TimedOut {} => {
                Ok(json!({"action": "cancel"}))
            }
        },
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { .. }) => {
            Err(ReplyTranslationFault::WrongEndingKind)
        }
        ReplyKind::LocalRefusal(_) => Ok(json!({"action": "cancel"})),
    }
}

#[cfg(test)]
#[path = "translate_form_test.rs"]
mod tests;
