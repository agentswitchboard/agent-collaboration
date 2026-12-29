//! Lossless translation and Mac-side rule validation for ACP session form elicitations
//! (`elicitation/create`).

use std::collections::{BTreeSet, HashSet};

use agent_client_protocol::schema::v1::{
    CreateElicitationRequest, ElicitationMode, ElicitationPropertySchema, ElicitationScope,
    MultiSelectItems,
};
use approval_request_protocol::{
    ChoiceOption, ChoiceOptions, Description, Label, MAX_OFFERED_OPTIONS, MAX_QUESTION_FIELDS,
    MultiChoiceSelection, OfferedOptionId, QuestionField, QuestionFieldId, QuestionFields,
    QuestionOffer,
};
use serde_json::Value;
use switchboard_approval_ports::{ProviderAskOffer, UncarriableAsk, UncarriableShape};

use super::{
    form_decimal::ExactDecimal,
    form_rules::{
        NumberRules, TextRules, append_field_notes, default_presentation, format_boolean_default,
        format_choice_rules, format_multi_choice_default, format_number_rules, format_string_rules,
        resolve_choice_default, resolve_integer_default, resolve_multi_choice_default,
        resolve_number_default, resolve_text_default,
    },
};

/// Per-wait ordered mapping from protocol ordinals back to ACP form property names,
/// display labels, option values, and Mac-enforced field rules.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FormReplyTable {
    pub(super) fields: Vec<FormFieldMapping>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct FormFieldMapping {
    pub(super) field_id: QuestionFieldId,
    pub(super) property_name: String,
    pub(super) label: String,
    pub(super) required: bool,
    pub(super) default_value: Option<Value>,
    pub(super) kind: FormFieldKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum FormFieldKind {
    Text(TextRules),
    Number(NumberRules),
    Boolean,
    SingleChoice {
        option_values: Vec<String>,
        rules: TextRules,
    },
    MultiChoice {
        option_values: Vec<String>,
        min: usize,
        max: usize,
    },
}

fn impossible_rule(detail: String) -> UncarriableAsk {
    UncarriableAsk::InvalidOffer(UncarriableShape::ImpossibleRule { detail })
}

fn unsupported_detail(detail: String) -> UncarriableAsk {
    UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedDetail { detail })
}

fn display_label(title: Option<&str>, name: &str) -> String {
    match title {
        Some(title) if !title.trim().is_empty() => title.to_owned(),
        _ => name.to_owned(),
    }
}

/// Validates and translates an ACP session form elicitation.
/// Number/integer fields become `QuestionField::Number`; rules and defaults are shown in
/// plain words at the end of each field's description and checked on the Mac on reply.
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
        return Err(unsupported_detail(
            "uses a mode that cannot be shown".to_owned(),
        ));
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
    if properties.is_empty() {
        return Err(UncarriableAsk::InvalidOffer(UncarriableShape::NoFields));
    }
    if properties.len() > MAX_QUESTION_FIELDS {
        return Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::TooManyFields {
                count: properties.len(),
                maximum: MAX_QUESTION_FIELDS,
            },
        ));
    }
    let required: HashSet<&str> = form
        .requested_schema
        .required
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(String::as_str)
        .collect();
    if let Some(missing) = form
        .requested_schema
        .required
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .find(|name| !properties.contains_key(name.as_str()))
    {
        return Err(unsupported_detail(format!(
            "marks \"{missing}\" as required, but that field is missing"
        )));
    }

    let mut fields = Vec::with_capacity(properties.len());
    let mut mappings = Vec::with_capacity(properties.len());

    for (index, (name, schema)) in properties.iter().enumerate() {
        let field_id = u8::try_from(index + 1)
            .ok()
            .and_then(|value| QuestionFieldId::new(value).ok())
            .ok_or_else(unsupported)?;
        let is_required = required.contains(name.as_str());

        let (field, kind, field_label, default_value) =
            translate_property(field_id.clone(), name, schema, is_required)?;

        fields.push(field);
        mappings.push(FormFieldMapping {
            field_id,
            property_name: name.clone(),
            label: field_label,
            required: is_required,
            default_value,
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

fn translate_property(
    field_id: QuestionFieldId,
    name: &str,
    schema: &ElicitationPropertySchema,
    is_required: bool,
) -> Result<(QuestionField, FormFieldKind, String, Option<Value>), UncarriableAsk> {
    let unsupported = || UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedShape);
    match schema {
        ElicitationPropertySchema::Number(number_schema) => {
            let label_name = display_label(number_schema.title.as_deref(), name);
            let label = Label::new(
                number_schema
                    .title
                    .clone()
                    .unwrap_or_else(|| name.to_owned()),
            )
            .map_err(|_| unsupported())?;
            let minimum = number_schema
                .minimum
                .map(|value| {
                    ExactDecimal::from_finite_f64(value).ok_or_else(|| {
                        impossible_rule(format!("non-finite minimum on \"{label_name}\""))
                    })
                })
                .transpose()?;
            let maximum = number_schema
                .maximum
                .map(|value| {
                    ExactDecimal::from_finite_f64(value).ok_or_else(|| {
                        impossible_rule(format!("non-finite maximum on \"{label_name}\""))
                    })
                })
                .transpose()?;
            if let (Some(min), Some(max)) = (&minimum, &maximum)
                && min > max
            {
                return Err(impossible_rule(format!(
                    "minimum ({min}) is above maximum ({max}) on \"{label_name}\""
                )));
            }
            let default = number_schema
                .default
                .map(|value| {
                    ExactDecimal::from_finite_f64(value).ok_or_else(|| {
                        impossible_rule(format!("non-finite default on \"{label_name}\""))
                    })
                })
                .transpose()?;
            let rules = NumberRules {
                is_integer: false,
                minimum,
                maximum,
            };
            let fill_default = resolve_number_default(is_required, default.as_ref(), &rules);
            let notes = format_number_rules(
                false,
                rules.minimum.as_ref(),
                rules.maximum.as_ref(),
                default
                    .as_ref()
                    .map(|def| (def, default_presentation(&fill_default))),
            );
            let description = append_field_notes(number_schema.description.clone(), &notes)?;
            Ok((
                QuestionField::Number {
                    field_id,
                    label,
                    description,
                    required: is_required,
                },
                FormFieldKind::Number(rules),
                label_name,
                fill_default,
            ))
        }
        ElicitationPropertySchema::Integer(int_schema) => {
            let label_name = display_label(int_schema.title.as_deref(), name);
            let label = Label::new(int_schema.title.clone().unwrap_or_else(|| name.to_owned()))
                .map_err(|_| unsupported())?;
            let minimum = int_schema.minimum.map(ExactDecimal::from_i64);
            let maximum = int_schema.maximum.map(ExactDecimal::from_i64);
            if let (Some(min), Some(max)) = (&minimum, &maximum)
                && min > max
            {
                return Err(impossible_rule(format!(
                    "minimum ({min}) is above maximum ({max}) on \"{label_name}\""
                )));
            }
            let default = int_schema.default.map(ExactDecimal::from_i64);
            let rules = NumberRules {
                is_integer: true,
                minimum,
                maximum,
            };
            let fill_default = resolve_integer_default(is_required, int_schema.default, &rules);
            let notes = format_number_rules(
                true,
                rules.minimum.as_ref(),
                rules.maximum.as_ref(),
                default
                    .as_ref()
                    .map(|def| (def, default_presentation(&fill_default))),
            );
            let description = append_field_notes(int_schema.description.clone(), &notes)?;
            Ok((
                QuestionField::Number {
                    field_id,
                    label,
                    description,
                    required: is_required,
                },
                FormFieldKind::Number(rules),
                label_name,
                fill_default,
            ))
        }
        ElicitationPropertySchema::String(string_schema) => {
            let label_name = display_label(string_schema.title.as_deref(), name);
            if string_schema.one_of.is_some() && string_schema.enum_values.is_some() {
                return Err(unsupported_detail(format!(
                    "defines both enum and oneOf on \"{label_name}\""
                )));
            }
            if let (Some(min), Some(max)) = (string_schema.min_length, string_schema.max_length)
                && min > max
            {
                return Err(impossible_rule(format!(
                    "minimum length ({min}) is above maximum length ({max}) on \"{label_name}\""
                )));
            }
            let label = Label::new(
                string_schema
                    .title
                    .clone()
                    .unwrap_or_else(|| name.to_owned()),
            )
            .map_err(|_| unsupported())?;
            let rules = TextRules {
                min_length: string_schema.min_length,
                max_length: string_schema.max_length,
                pattern: string_schema.pattern.clone(),
            };
            let single_choice = if let Some(titled) = &string_schema.one_of {
                Some(build_choice_options(titled.iter().map(|opt| {
                    (
                        opt.value.as_str(),
                        opt.title.as_str(),
                        opt.description.as_deref(),
                    )
                }))?)
            } else if let Some(values) = &string_schema.enum_values {
                Some(build_choice_options(
                    values.iter().map(|v| (v.as_str(), v.as_str(), None)),
                )?)
            } else {
                None
            };
            if let Some((options, option_values, option_titles)) = single_choice {
                let fill_default = resolve_choice_default(
                    is_required,
                    &label_name,
                    string_schema.default.as_deref(),
                    &option_values,
                    &rules,
                );
                let notes = format_choice_rules(
                    string_schema.min_length,
                    string_schema.max_length,
                    string_schema.pattern.as_deref(),
                    string_schema.format,
                    string_schema
                        .default
                        .as_deref()
                        .map(|def| (def, default_presentation(&fill_default))),
                    &option_values,
                    &option_titles,
                );
                let description = append_field_notes(string_schema.description.clone(), &notes)?;
                Ok((
                    QuestionField::SingleChoice {
                        field_id,
                        label,
                        description,
                        required: is_required,
                        options,
                    },
                    FormFieldKind::SingleChoice {
                        option_values,
                        rules,
                    },
                    label_name,
                    fill_default,
                ))
            } else {
                let fill_default = resolve_text_default(
                    is_required,
                    &label_name,
                    string_schema.default.as_deref(),
                    &rules,
                );
                let notes = format_string_rules(
                    string_schema.min_length,
                    string_schema.max_length,
                    string_schema.pattern.as_deref(),
                    string_schema.format,
                    string_schema
                        .default
                        .as_deref()
                        .map(|def| (def, default_presentation(&fill_default))),
                );
                let description = append_field_notes(string_schema.description.clone(), &notes)?;
                Ok((
                    QuestionField::Text {
                        field_id,
                        label,
                        description,
                        required: is_required,
                    },
                    FormFieldKind::Text(rules),
                    label_name,
                    fill_default,
                ))
            }
        }
        ElicitationPropertySchema::Boolean(bool_schema) => {
            let label_name = display_label(bool_schema.title.as_deref(), name);
            let label = Label::new(bool_schema.title.clone().unwrap_or_else(|| name.to_owned()))
                .map_err(|_| unsupported())?;
            let fill_default = (!is_required)
                .then(|| bool_schema.default.map(Value::Bool))
                .flatten();
            let notes = format_boolean_default(
                bool_schema
                    .default
                    .map(|val| (val, default_presentation(&fill_default))),
            );
            let description = append_field_notes(bool_schema.description.clone(), &notes)?;
            Ok((
                QuestionField::Boolean {
                    field_id,
                    label,
                    description,
                    required: is_required,
                },
                FormFieldKind::Boolean,
                label_name,
                fill_default,
            ))
        }
        ElicitationPropertySchema::Array(array_schema) => {
            let label_name = display_label(array_schema.title.as_deref(), name);
            let label = Label::new(
                array_schema
                    .title
                    .clone()
                    .unwrap_or_else(|| name.to_owned()),
            )
            .map_err(|_| unsupported())?;
            let (options, option_values, option_titles) = match &array_schema.items {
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
                _ => {
                    return Err(unsupported_detail(format!(
                        "unsupported choice items on \"{label_name}\""
                    )));
                }
            };
            let option_count = options.as_slice().len();
            let option_count_u64 = u64::try_from(option_count).unwrap_or(u64::MAX);
            if let (Some(min), Some(max)) = (array_schema.min_items, array_schema.max_items)
                && min > max
            {
                return Err(impossible_rule(format!(
                    "minimum choices ({min}) is above maximum choices ({max}) on \"{label_name}\""
                )));
            }
            let min = match array_schema.min_items {
                Some(min_items) if min_items > option_count_u64 => {
                    return Err(impossible_rule(format!(
                        "requires at least {min_items} choices on \"{label_name}\", but only {option_count} are offered"
                    )));
                }
                Some(min_items) => Some(u8::try_from(min_items).map_err(|_| {
                    impossible_rule(format!(
                        "requires at least {min_items} choices on \"{label_name}\", but only {option_count} are offered"
                    ))
                })?),
                None => None,
            };
            // A maximum above (or equal to) the number of choices is no limit.
            let max = match array_schema.max_items {
                Some(max_items) if max_items >= option_count_u64 => None,
                Some(max_items) => Some(u8::try_from(max_items).map_err(|_| unsupported())?),
                None => None,
            };
            let selection = MultiChoiceSelection::new(options, min, max).map_err(|_| {
                impossible_rule(format!("invalid choice count range on \"{label_name}\""))
            })?;
            let bounds = selection.counts();
            let (min_count, max_count) = (*bounds.start(), *bounds.end());
            let fill_default = resolve_multi_choice_default(
                is_required,
                array_schema.default.as_deref(),
                &option_values,
                min_count,
                max_count,
            );
            let notes = format_multi_choice_default(
                array_schema
                    .default
                    .as_deref()
                    .map(|defs| (defs, default_presentation(&fill_default))),
                &option_values,
                &option_titles,
            );
            let description = append_field_notes(array_schema.description.clone(), &notes)?;
            Ok((
                QuestionField::MultiChoice {
                    field_id,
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
                label_name,
                fill_default,
            ))
        }
        ElicitationPropertySchema::Other(other) => Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::UnknownFieldKind {
                kind: other.type_.clone(),
            },
        )),
        _ => Err(unsupported()),
    }
}

fn build_choice_options<'a>(
    entries: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>)>,
) -> Result<(ChoiceOptions, Vec<String>, Vec<String>), UncarriableAsk> {
    let invalid = || UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedShape);
    let mut seen = BTreeSet::new();
    let mut options = Vec::new();
    let mut values = Vec::new();
    let mut titles = Vec::new();
    let mut total_count = 0_usize;
    for (index, (value, title, description)) in entries.enumerate() {
        total_count = index + 1;
        if index >= MAX_OFFERED_OPTIONS {
            continue;
        }
        if !seen.insert(value) {
            return Err(unsupported_detail(format!(
                "duplicate choice value \"{value}\""
            )));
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
        titles.push(title.to_owned());
    }
    if total_count == 0 {
        return Err(UncarriableAsk::InvalidOffer(UncarriableShape::NoOptions));
    }
    if total_count > MAX_OFFERED_OPTIONS {
        return Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::TooManyOptions {
                count: total_count,
                maximum: MAX_OFFERED_OPTIONS,
            },
        ));
    }
    let options = ChoiceOptions::new(options).map_err(|_| invalid())?;
    Ok((options, values, titles))
}

#[cfg(test)]
#[path = "translate_form_test.rs"]
mod tests;
