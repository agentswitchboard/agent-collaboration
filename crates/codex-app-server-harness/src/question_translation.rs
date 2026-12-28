//! The wire keeps native keys and values local. Custody sees only the offered ordinals.
use crate::{NativeAnswerTable, permission_translation::clip};
use approval_request_protocol::{
    Answer, ChoiceOption, ChoiceOptions, DESCRIPTION_MAX_CHARACTERS, Description, Label,
    MultiChoiceSelection, OfferView, OfferedOptionId, QuestionAnswer, QuestionAnswerValue,
    QuestionField, QuestionFieldId, QuestionFields, QuestionOffer, check_answer,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Question {
    id: String,
    header: String,
    question: String,
    #[serde(default)]
    is_secret: bool,
    #[serde(default)]
    is_other: bool,
    options: Option<Vec<QuestionOption>>,
}
#[derive(Deserialize)]
struct QuestionOption {
    label: String,
    description: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Form {
    #[serde(rename = "$schema")]
    _schema: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    properties: BTreeMap<String, Field>,
    #[serde(default)]
    required: Vec<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Field {
    #[serde(rename = "type")]
    kind: String,
    title: Option<String>,
    description: Option<String>,

    #[serde(rename = "enum")]
    values: Option<Vec<String>>,
    enum_names: Option<Vec<String>>,
    #[serde(alias = "anyOf")]
    one_of: Option<Vec<TitledChoice>>,
    items: Option<Items>,
    min_items: Option<u8>,
    max_items: Option<u8>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Items {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(rename = "enum")]
    values: Option<Vec<String>>,
    #[serde(alias = "anyOf")]
    one_of: Option<Vec<TitledChoice>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TitledChoice {
    #[serde(rename = "const")]
    value: String,
    title: String,
}

struct NativeField {
    name: String,
    values: Vec<String>,
    multiple: bool,
}

fn field_id(index: usize) -> Option<QuestionFieldId> {
    QuestionFieldId::new(u8::try_from(index + 1).ok()?).ok()
}

fn choices(values: &[String], labels: &[String]) -> Option<ChoiceOptions> {
    if values.len() != labels.len() || values.iter().collect::<BTreeSet<_>>().len() != values.len()
    {
        return None;
    }
    let options = labels
        .iter()
        .enumerate()
        .map(|(i, label)| {
            Some(ChoiceOption {
                option_id: OfferedOptionId::new(u8::try_from(i + 1).ok()?).ok()?,
                label: Label::new(label.clone()).ok()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    ChoiceOptions::new(options).ok()
}

pub(crate) fn questions(params: &Value) -> Option<NativeAnswerTable> {
    let questions: Vec<Question> = serde_json::from_value(params.get("questions")?.clone()).ok()?;
    let mut fields = Vec::new();
    let mut mapping = BTreeMap::new();
    let mut names = BTreeSet::new();
    for (index, q) in questions.into_iter().enumerate() {
        if q.is_secret || q.id.is_empty() || !names.insert(q.id.clone()) {
            return None;
        }
        let id = field_id(index)?;
        let label = Label::new(q.header).ok()?;
        let mut text = q.question;
        let mut values = Vec::new();
        for option in q.options.unwrap_or_default() {
            text.push_str(&format!("\n{}: {}", option.label, option.description));
            values.push(option.label);
        }
        // Codex accepts a free-text answer in addition to the suggestions for isOther.
        let free = values.is_empty() || q.is_other;
        if q.is_other {
            text.push_str("\nYou may also enter a different answer.");
        }
        let description = Some(Description::new(clip(text, DESCRIPTION_MAX_CHARACTERS)).ok()?);
        let field = if free {
            QuestionField::Text {
                field_id: id.clone(),
                label,
                description,
                required: true,
            }
        } else {
            QuestionField::SingleChoice {
                field_id: id.clone(),
                label,
                description,
                required: true,
                options: choices(&values, &values)?,
            }
        };
        fields.push(field);
        mapping.insert(
            id,
            NativeField {
                name: q.id,
                values,
                multiple: false,
            },
        );
    }
    table("Answer the Codex questions".into(), fields, mapping, false)
}

fn enum_choices(
    values: Option<Vec<String>>,
    labels: Option<Vec<String>>,
    titled: Option<Vec<TitledChoice>>,
) -> Option<(ChoiceOptions, Vec<String>)> {
    let (raw, labels) = match (values, labels, titled) {
        (Some(raw), labels, None) => {
            let labels = labels.unwrap_or_else(|| raw.clone());
            (raw, labels)
        }
        (None, None, Some(titled)) => titled.into_iter().map(|c| (c.value, c.title)).unzip(),
        _ => return None,
    };
    Some((choices(&raw, &labels)?, raw))
}

pub(crate) fn form(params: &Value) -> Option<NativeAnswerTable> {
    let schema: Form = serde_json::from_value(params.get("requestedSchema")?.clone()).ok()?;
    if schema.kind != "object"
        || schema
            .required
            .iter()
            .any(|k| !schema.properties.contains_key(k))
    {
        return None;
    }
    let mut fields = Vec::new();
    let mut mapping = BTreeMap::new();
    for (index, (name, spec)) in schema.properties.into_iter().enumerate() {
        let field_id = field_id(index)?;
        let label = Label::new(spec.title.unwrap_or_else(|| name.clone())).ok()?;
        let description = spec
            .description
            .map(|d| Description::new(clip(d, DESCRIPTION_MAX_CHARACTERS)))
            .transpose()
            .ok()?;
        let required = schema.required.contains(&name);
        let mut native = NativeField {
            name,
            values: Vec::new(),
            multiple: false,
        };

        let has_choices =
            spec.values.is_some() || spec.one_of.is_some() || spec.enum_names.is_some();
        if spec.kind != "array"
            && (spec.items.is_some() || spec.min_items.is_some() || spec.max_items.is_some())
        {
            return None;
        }
        let field = match spec.kind.as_str() {
            "string" if has_choices => {
                let (options, values) = enum_choices(spec.values, spec.enum_names, spec.one_of)?;
                native.values = values;
                QuestionField::SingleChoice {
                    field_id,
                    label,
                    description,
                    required,
                    options,
                }
            }
            "array" if !has_choices => {
                let items = spec.items?;
                if items.kind.as_deref().is_some_and(|v| v != "string") {
                    return None;
                }
                let (options, values) = enum_choices(items.values, None, items.one_of)?;
                native.values = values;
                native.multiple = true;
                let selection =
                    MultiChoiceSelection::new(options, spec.min_items, spec.max_items).ok()?;
                QuestionField::MultiChoice {
                    field_id,
                    label,
                    description,
                    required,
                    selection,
                }
            }
            "string" => QuestionField::Text {
                field_id,
                label,
                description,
                required,
            },
            "boolean" if !has_choices => QuestionField::Boolean {
                field_id,
                label,
                description,
                required,
            },
            "number" if !has_choices => QuestionField::Number {
                field_id,
                label,
                description,
                required,
            },
            _ => return None,
        };
        mapping.insert(field.field_id().clone(), native);
        fields.push(field);
    }
    let prompt = format!(
        "{}: {}",
        params.get("serverName")?.as_str()?,
        params.get("message")?.as_str()?
    );
    table(prompt, fields, mapping, true)
}

fn table(
    prompt: String,
    fields: Vec<QuestionField>,
    mapping: BTreeMap<QuestionFieldId, NativeField>,
    form: bool,
) -> Option<NativeAnswerTable> {
    let offer = QuestionOffer::new(
        Description::new(clip(prompt, DESCRIPTION_MAX_CHARACTERS)).ok()?,
        QuestionFields::new(fields).ok()?,
    )
    .ok()?;
    let view = OfferView::ProviderQuestion {
        offer: offer.clone(),
    };
    Some(NativeAnswerTable::question(offer, move |answer| {
        check_answer(
            &view,
            &Answer::Question {
                answer: answer.clone(),
            },
        )
        .ok()?;
        let QuestionAnswer::Answered { fields } = answer else {
            return Some(if form {
                json!({"action":"decline"})
            } else {
                json!({"answers":{}})
            });
        };
        let mut content = Map::new();
        for field in fields {
            let native = mapping.get(&field.field_id)?;
            let value = match field.value {
                QuestionAnswerValue::Text { value } => Value::String(value),
                QuestionAnswerValue::Boolean { value } => Value::Bool(value),
                QuestionAnswerValue::Number { value } => {
                    let number: serde_json::Number = value.as_str().parse().ok()?;
                    if number.to_string() != value.as_str() {
                        return None;
                    }
                    Value::Number(number)
                }
                QuestionAnswerValue::SelectedOptions {
                    selected_option_ids,
                } => {
                    let values = selected_option_ids
                        .into_iter()
                        .map(|id| {
                            native
                                .values
                                .get(usize::from(id.get()).checked_sub(1)?)
                                .cloned()
                                .map(Value::String)
                        })
                        .collect::<Option<Vec<_>>>()?;
                    if native.multiple {
                        Value::Array(values)
                    } else {
                        values.into_iter().next()?
                    }
                }
            };
            content.insert(
                native.name.clone(),
                if form {
                    value
                } else {
                    json!({"answers":[value]})
                },
            );
        }
        Some(if form {
            json!({"action":"accept","content":content})
        } else {
            json!({"answers":content})
        })
    }))
}

#[cfg(test)]
#[path = "question_translation_test.rs"]
mod tests;
