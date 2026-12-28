//! The wire keeps native keys and values local. Custody sees only the offered ordinals.
use crate::native_answer_table::NativeAnswerTable;
use acp_client_runtime::approval_bridge::{
    FormReplyOutcome, encode_form_reply, translate_form_request,
};
use approval_request_protocol::HolderEnding;
use approval_request_protocol::{
    Answer, ChoiceOption, ChoiceOptions, Description, Label, OfferView, OfferedOptionId,
    QuestionAnswer, QuestionAnswerValue, QuestionField, QuestionFieldId, QuestionFields,
    QuestionOffer, check_answer,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use switchboard_approval_ports::{
    ProviderAskEnding, ProviderAskOffer, ReplyKind, UncarriableAsk, UncarriableShape,
};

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

struct NativeField {
    name: String,
    values: Vec<String>,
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
        let mut labels = Vec::new();
        for option in q.options.unwrap_or_default() {
            let description = option.description.trim();
            let display = if description.is_empty() || description == option.label.trim() {
                option.label.clone()
            } else if option.label.trim().is_empty() {
                description.to_owned()
            } else {
                format!("{} – {description}", option.label)
            };
            if q.is_other {
                text.push_str(&format!("\n{display}"));
            }
            labels.push(display);
            values.push(option.label);
        }
        // Codex accepts a free-text answer in addition to the suggestions for isOther.
        let free = values.is_empty() || q.is_other;
        if q.is_other {
            text.push_str("\nYou may also enter a different answer.");
        }
        let description = Some(Description::new(text).ok()?);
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
                options: choices(&values, &labels)?,
            }
        };
        fields.push(field);
        mapping.insert(id, NativeField { name: q.id, values });
    }
    let offer = QuestionOffer::new(
        Description::new("Answer the Codex questions").ok()?,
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
            return Some(json!({"answers":{}}));
        };
        let mut content = Map::new();
        for field in fields {
            let native = mapping.get(&field.field_id)?;
            let value = match field.value {
                QuestionAnswerValue::Text { value } => Value::String(value),
                QuestionAnswerValue::Boolean { .. } | QuestionAnswerValue::Number { .. } => {
                    return None;
                }
                QuestionAnswerValue::SelectedOptions {
                    selected_option_ids,
                } => {
                    let id = selected_option_ids.first()?;
                    Value::String(
                        native
                            .values
                            .get(usize::from(id.get()).checked_sub(1)?)?
                            .clone(),
                    )
                }
            };
            content.insert(native.name.clone(), json!({"answers":[value]}));
        }
        Some(json!({"answers":content}))
    }))
}

pub(crate) fn form(params: &Value) -> Result<NativeAnswerTable, &'static str> {
    const INVALID: &str = "Form cannot be represented exactly";
    let server = params["serverName"].as_str().ok_or(INVALID)?;
    let message = params["message"].as_str().ok_or(INVALID)?;
    let request = serde_json::from_value(json!({
        "sessionId": params["threadId"],
        "mode": "form",
        "message": format!("{server}: {message}"),
        "requestedSchema": params["requestedSchema"]
    }))
    .map_err(|_| "Cannot read the requested form schema")?;
    let (_, offer, table) = translate_form_request(&request).map_err(|reason| match reason {
        UncarriableAsk::TooLarge { .. } => "Form is too large to send",
        UncarriableAsk::InvalidOffer(shape) => match shape {
            UncarriableShape::ImpossibleRule { .. } => "Form has an impossible rule",
            UncarriableShape::NoFields => "Form has no fields",
            UncarriableShape::NoOptions => "Form has no choices",
            UncarriableShape::TooManyFields { .. } => "Form has too many fields",
            UncarriableShape::TooManyOptions { .. } => "Form has too many choices",
            UncarriableShape::UnknownFieldKind { .. } => "Form has an unsupported field type",
            _ => INVALID,
        },
        _ => INVALID,
    })?;
    let ProviderAskOffer::ProviderQuestion { offer: question } = &offer else {
        return Err(INVALID);
    };
    let view = OfferView::ProviderQuestion {
        offer: question.clone(),
    };
    Ok(NativeAnswerTable::form(offer, move |reply| {
        // ACP encodes unanswered requests as cancel. Codex must receive an error instead.
        let ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::Decided { answer, .. },
        }) = &reply
        else {
            return None;
        };
        check_answer(
            &view,
            &Answer::Question {
                answer: answer.clone(),
            },
        )
        .ok()?;
        match encode_form_reply(&table, reply).ok()? {
            FormReplyOutcome::Wire(value) => Some(value),
            FormReplyOutcome::BreaksRule { .. } => None,
        }
    }))
}
