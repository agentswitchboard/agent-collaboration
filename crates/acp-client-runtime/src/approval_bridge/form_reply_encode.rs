//! Mac-side rule validation and ACP `CreateElicitationResponse` encoding for
//! answered session form elicitations.

use std::collections::BTreeMap;

use approval_request_protocol::{
    HolderEnding, QuestionAnswer, QuestionAnswerValue, QuestionFieldAnswer,
};
use serde_json::{Map, Value, json};
use switchboard_approval_ports::{ProviderAskEnding, ReplyKind};

use super::{
    ReplyTranslationFault,
    form_rules::{check_number_answer, check_text_answer, format_rule_violations},
    translate_form::{FormFieldKind, FormReplyTable},
};

/// Result of encoding a custody reply for an ACP form elicitation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FormReplyOutcome {
    /// Reply fits every schema rule and can be sent verbatim to the agent.
    Wire(Value),
    /// Central accepted and saved the person's answer, but one or more fields broke
    /// a form rule. The agent gets no value and hears the reason with the person's words.
    BreaksRule { detail: String },
}

/// Checks and encodes a started custody reply into ACP's `CreateElicitationResponse` JSON.
/// Crucially, an all-optional form answered with empty content writes `{"action":"accept","content":{}}`.
/// When the person's answer violates a form rule, returns `FormReplyOutcome::BreaksRule` carrying
/// the person's exact words so the agent hears the reason and the turn continues.
pub fn encode_form_reply(
    table: &FormReplyTable,
    reply: ReplyKind,
) -> Result<FormReplyOutcome, ReplyTranslationFault> {
    match reply {
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion { ending }) => match ending {
            HolderEnding::Decided {
                answer: QuestionAnswer::Answered { fields },
                ..
            } => encode_answered_form(table, fields.into()),
            HolderEnding::Decided {
                answer: QuestionAnswer::Declined {},
                ..
            } => Ok(FormReplyOutcome::Wire(json!({"action": "decline"}))),
            HolderEnding::Cancelled { .. } | HolderEnding::TimedOut {} => {
                Ok(FormReplyOutcome::Wire(json!({"action": "cancel"})))
            }
        },
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { .. }) => {
            Err(ReplyTranslationFault::WrongEndingKind)
        }
        ReplyKind::LocalRefusal(_) => Ok(FormReplyOutcome::Wire(json!({"action": "cancel"}))),
    }
}

fn encode_answered_form(
    table: &FormReplyTable,
    fields: Vec<QuestionFieldAnswer>,
) -> Result<FormReplyOutcome, ReplyTranslationFault> {
    let mut by_field = BTreeMap::new();
    for entry in fields {
        if by_field.insert(entry.field_id, entry.value).is_some() {
            return Err(ReplyTranslationFault::DuplicateFieldOrdinal);
        }
    }
    let mut content = Map::new();
    let mut violations = Vec::new();
    let mut other_answers = Vec::new();

    for mapping in &table.fields {
        let Some(value) = by_field.remove(&mapping.field_id) else {
            if mapping.required {
                return Err(ReplyTranslationFault::MissingRequiredField);
            }
            if let Some(default_value) = &mapping.default_value {
                content.insert(mapping.property_name.clone(), default_value.clone());
            }
            continue;
        };
        match (&mapping.kind, value) {
            (FormFieldKind::Text(rules), QuestionAnswerValue::Text { value }) => {
                if value.is_empty()
                    && let Some(default_value) = &mapping.default_value
                {
                    content.insert(mapping.property_name.clone(), default_value.clone());
                    continue;
                }
                match check_text_answer(&mapping.label, rules, &value) {
                    Ok(()) => {
                        let shown = serde_json::to_string(&value)
                            .unwrap_or_else(|_| format!("\"{value}\""));
                        other_answers.push((mapping.label.clone(), shown));
                        content.insert(mapping.property_name.clone(), Value::String(value));
                    }
                    Err(violation) => violations.push(violation),
                }
            }
            (FormFieldKind::Number(rules), QuestionAnswerValue::Number { value }) => {
                match check_number_answer(&mapping.label, rules, &value) {
                    Ok(encoded) => {
                        other_answers.push((mapping.label.clone(), value.as_str().to_owned()));
                        content.insert(mapping.property_name.clone(), encoded);
                    }
                    Err(violation) => violations.push(violation),
                }
            }
            (FormFieldKind::Boolean, QuestionAnswerValue::Boolean { value }) => {
                other_answers.push((
                    mapping.label.clone(),
                    if value { "true" } else { "false" }.to_owned(),
                ));
                content.insert(mapping.property_name.clone(), Value::Bool(value));
            }
            (
                FormFieldKind::SingleChoice {
                    option_values,
                    rules,
                },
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
                match check_text_answer(&mapping.label, rules, raw) {
                    Ok(()) => {
                        let shown =
                            serde_json::to_string(raw).unwrap_or_else(|_| format!("\"{raw}\""));
                        other_answers.push((mapping.label.clone(), shown));
                        content.insert(mapping.property_name.clone(), Value::String(raw.clone()));
                    }
                    Err(violation) => violations.push(violation),
                }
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
                if selected_option_ids.is_empty()
                    && let Some(default_value) = &mapping.default_value
                {
                    content.insert(mapping.property_name.clone(), default_value.clone());
                    continue;
                }
                if selected_option_ids.len() < *min || selected_option_ids.len() > *max {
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
                let shown = serde_json::to_string(&selected).unwrap_or_default();
                other_answers.push((mapping.label.clone(), shown));
                content.insert(mapping.property_name.clone(), Value::Array(selected));
            }
            (
                FormFieldKind::Text(_)
                | FormFieldKind::Number(_)
                | FormFieldKind::Boolean
                | FormFieldKind::SingleChoice { .. }
                | FormFieldKind::MultiChoice { .. },
                QuestionAnswerValue::Text { .. }
                | QuestionAnswerValue::Number { .. }
                | QuestionAnswerValue::Boolean { .. }
                | QuestionAnswerValue::SelectedOptions { .. },
            ) => return Err(ReplyTranslationFault::InvalidFieldValue),
        }
    }
    if !by_field.is_empty() {
        return Err(ReplyTranslationFault::UnknownFieldOrdinal);
    }
    if !violations.is_empty() {
        return Ok(FormReplyOutcome::BreaksRule {
            detail: format_rule_violations(&violations, &other_answers),
        });
    }
    Ok(FormReplyOutcome::Wire(
        json!({"action": "accept", "content": content}),
    ))
}
