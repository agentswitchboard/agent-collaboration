//! Unit tests for `translate_form`: empty choice options and description-only labels.

use agent_client_protocol::schema::v1::CreateElicitationRequest;
use approval_request_protocol::{
    DecidedBy, HolderEnding, OfferedOptionId, QuestionAnswer, QuestionAnswerValue, QuestionField,
    QuestionFieldAnswer, QuestionFieldId,
};
use serde_json::json;
use switchboard_approval_ports::{ProviderAskEnding, ProviderAskOffer, ReplyKind};

use super::translate_form_request;
use crate::approval_bridge::{FormReplyOutcome, encode_form_reply};

#[test]
fn empty_choice_reaches_a_person_and_answers_empty_string_and_uses_description_alone() {
    let form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-empty-choice",
        "message": "Choose option",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "plain": {
                    "type": "string",
                    "enum": ["", "a"]
                },
                "described": {
                    "type": "string",
                    "oneOf": [
                        {"const": "", "title": "", "description": "None"},
                        {"const": "a", "title": "A"}
                    ]
                }
            },
            "required": ["plain", "described"]
        }
    }))
    .expect("valid form");

    let (_, offer, table) = translate_form_request(&form).expect("empty choice must be offered");
    let ProviderAskOffer::ProviderQuestion { offer } = offer else {
        panic!("expected ProviderQuestion");
    };
    let fields = offer.fields().as_slice();
    // `properties` is ordered alphabetically by property name: `described` then `plain`.
    let QuestionField::SingleChoice {
        options: described_options,
        ..
    } = &fields[0]
    else {
        panic!("expected SingleChoice for described");
    };
    let described_labels: Vec<&str> = described_options
        .as_slice()
        .iter()
        .map(|opt| opt.label.as_str())
        .collect();
    assert_eq!(described_labels, vec!["None", "A"]);

    let QuestionField::SingleChoice {
        options: plain_options,
        ..
    } = &fields[1]
    else {
        panic!("expected SingleChoice for plain");
    };
    let plain_labels: Vec<&str> = plain_options
        .as_slice()
        .iter()
        .map(|opt| opt.label.as_str())
        .collect();
    assert_eq!(plain_labels, vec!["", "a"]);

    let decider = DecidedBy::Person {
        person_id: "01900000-0000-7000-8000-000000000099"
            .parse()
            .expect("person id"),
    };
    let pick = |field: u8, opt: u8| QuestionFieldAnswer {
        field_id: QuestionFieldId::new(field).expect("field"),
        value: QuestionAnswerValue::SelectedOptions {
            selected_option_ids: vec![OfferedOptionId::new(opt).expect("opt")],
        },
    };
    let answer = QuestionAnswer::answered(vec![pick(1, 1), pick(2, 1)]).expect("answer");
    let reply = encode_form_reply(
        &table,
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::Decided {
                answer,
                by: decider,
            },
        }),
    )
    .expect("encode reply");
    assert_eq!(
        reply,
        FormReplyOutcome::Wire(
            json!({"action": "accept", "content": {"plain": "", "described": ""}})
        )
    );
}
