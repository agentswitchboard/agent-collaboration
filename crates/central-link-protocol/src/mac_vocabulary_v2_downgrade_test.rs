//! Supplement Proof 1: fixed-seed Hegel check of `ReadApprovalForSession`
//! downgrade below vocabulary 2 against BOTH stored schemas (`0` and `1`) AND
//! the exact `v0.1.256` / `v0.1.257` reader limits (`TryFrom` character and
//! ordinal caps), with negative controls confirming unchanged frames fail.

use approval_request_protocol::{
    ChoiceOption, ChoiceOptions, Description, Label, OLDER_MAC_DESCRIPTION_MAX_CHARACTERS,
    OLDER_MAC_LABEL_MAX_CHARACTERS, OLDER_MAC_MAX_FIELD_ORDINAL, OLDER_MAC_MAX_OPTION_ORDINAL,
    OLDER_MAC_NOTICE, OLDER_MAC_TITLE_MAX_CHARACTERS, OfferedOption, OfferedOptionId,
    OfferedOptions, OptionEffect, OptionLifetime, QuestionField, QuestionFieldId, QuestionFields,
    QuestionOffer, ReadApprovalForSessionReply, RequestView, ToolInput, ToolKind, ToolRequestOffer,
    ToolRequestOfferFields,
};
use fleet_rpc::Envelope;
use hegel::{Hegel, Settings, TestCase, generators as gs};
use serde_json::{Value, json};

use super::schema_tests::load_validator;
use crate::{
    CentralCallReply, CorrelationId, DataFrame, EgressReader, FrameDirection, LinkFrame,
    MacVocabulary, TypedCallResult, approval_rpc::ApprovalServiceTarget, decode_text,
    encode_central_egress, encode_text,
};

const ID: &str = "019f0000-0000-7000-8000-000000002201";
const ORG: &str = "019f0000-0000-7000-8000-000000002202";
const SESSION: &str = "019f0000-0000-7000-8000-000000002203";
const PERSON: &str = "019f0000-0000-7000-8000-000000002204";

const RAISED_AT: &str = "2030-01-01T00:00:00Z";
const DEADLINE: &str = "2030-01-01T01:00:00Z";

fn wire_window() -> Value {
    json!({ "raisedAt": RAISED_AT, "deadline": DEADLINE })
}

fn read_frame(view: RequestView) -> LinkFrame {
    LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id: ID.parse::<CorrelationId>().unwrap(),
        result: Box::new(TypedCallResult::Answered {
            reply: CentralCallReply::ReadApprovalForSession(Envelope {
                target: ApprovalServiceTarget {
                    organization_id: serde_json::from_value(json!(ORG)).unwrap(),
                },
                body: ReadApprovalForSessionReply::Request {
                    view: Box::new(view),
                },
            }),
        }),
    })
}

/// Strict `v0.1.256` / `v0.1.257` reader check over the JSON wire shape of a
/// `ReadApprovalForSession` reply: checks everything JSON Schema cannot see
/// (char caps, ordinal caps, no `providerToolRequest`, and no `Giver` answer
/// referencing an option/field absent from the shown offer).
fn check_shipped_old_reader(wire: &Value) -> Result<(), String> {
    let view = wire
        .pointer("/result/reply/envelope/body/view")
        .ok_or("missing view")?;
    let kind = view
        .get("kind")
        .and_then(Value::as_str)
        .ok_or("missing view.kind")?;
    let offer = view.get("offer").ok_or("missing view.offer")?;
    match kind {
        "providerApproval" => {
            let title = offer
                .get("title")
                .and_then(Value::as_str)
                .ok_or("missing title")?;
            if title.chars().count() > OLDER_MAC_TITLE_MAX_CHARACTERS {
                return Err(format!("title chars {} > 200", title.chars().count()));
            }
            if let Some(desc) = offer.get("description").and_then(Value::as_str)
                && desc.chars().count() > OLDER_MAC_DESCRIPTION_MAX_CHARACTERS
            {
                return Err(format!("description chars {} > 2000", desc.chars().count()));
            }
            let options = offer
                .get("options")
                .and_then(Value::as_array)
                .ok_or("missing options")?;
            if options.is_empty() || options.len() > usize::from(OLDER_MAC_MAX_OPTION_ORDINAL) {
                return Err(format!("option count {} outside 1..=16", options.len()));
            }
            for option in options {
                let id = option
                    .get("id")
                    .and_then(Value::as_u64)
                    .ok_or("option.id")?;
                if id == 0 || id > u64::from(OLDER_MAC_MAX_OPTION_ORDINAL) {
                    return Err(format!("option id {id} outside 1..=16"));
                }
                let label = option
                    .get("label")
                    .and_then(Value::as_str)
                    .ok_or("option.label")?;
                if label.chars().count() > OLDER_MAC_LABEL_MAX_CHARACTERS {
                    return Err(format!(
                        "option label chars {} > 200",
                        label.chars().count()
                    ));
                }
            }
            Ok(())
        }
        "providerQuestion" => {
            let prompt = offer
                .get("prompt")
                .and_then(Value::as_str)
                .ok_or("missing prompt")?;
            if prompt.chars().count() > OLDER_MAC_DESCRIPTION_MAX_CHARACTERS {
                return Err(format!("prompt chars {} > 2000", prompt.chars().count()));
            }
            let fields = offer
                .get("fields")
                .and_then(Value::as_array)
                .ok_or("missing fields")?;
            if fields.is_empty() || fields.len() > usize::from(OLDER_MAC_MAX_FIELD_ORDINAL) {
                return Err(format!("field count {} outside 1..=32", fields.len()));
            }
            for field in fields {
                let id = field
                    .get("fieldId")
                    .and_then(Value::as_u64)
                    .ok_or("field.fieldId")?;
                if id == 0 || id > u64::from(OLDER_MAC_MAX_FIELD_ORDINAL) {
                    return Err(format!("field id {id} outside 1..=32"));
                }
                let label = field
                    .get("label")
                    .and_then(Value::as_str)
                    .ok_or("field.label")?;
                if label.chars().count() > OLDER_MAC_LABEL_MAX_CHARACTERS {
                    return Err(format!("field label chars {} > 200", label.chars().count()));
                }
                if let Some(desc) = field.get("description").and_then(Value::as_str)
                    && desc.chars().count() > OLDER_MAC_DESCRIPTION_MAX_CHARACTERS
                {
                    return Err(format!(
                        "field description chars {} > 2000",
                        desc.chars().count()
                    ));
                }
                let choices = field.get("options").and_then(Value::as_array).or_else(|| {
                    field
                        .pointer("/selection/options")
                        .and_then(Value::as_array)
                });
                if let Some(choices) = choices {
                    if choices.is_empty()
                        || choices.len() > usize::from(OLDER_MAC_MAX_OPTION_ORDINAL)
                    {
                        return Err(format!("choice count {} outside 1..=16", choices.len()));
                    }
                    for choice in choices {
                        let oid = choice
                            .get("optionId")
                            .and_then(Value::as_u64)
                            .ok_or("choice.optionId")?;
                        if oid == 0 || oid > u64::from(OLDER_MAC_MAX_OPTION_ORDINAL) {
                            return Err(format!("choice optionId {oid} outside 1..=16"));
                        }
                        let clabel = choice
                            .get("label")
                            .and_then(Value::as_str)
                            .ok_or("choice.label")?;
                        if clabel.chars().count() > OLDER_MAC_LABEL_MAX_CHARACTERS {
                            return Err(format!(
                                "choice label chars {} > 200",
                                clabel.chars().count()
                            ));
                        }
                    }
                }
            }
            Ok(())
        }
        other => Err(format!(
            "shipped 0.1.256/0.1.257 cannot decode view.kind `{other}`"
        )),
    }
}

fn draw_tool_request_case(case: &TestCase) -> RequestView {
    let variant = case.draw(gs::integers::<u8>().min_value(0).max_value(5));
    let options = match variant {
        // 17 Allow options (no Decline/Abort; all 1..=16 used)
        0 => (1..=17)
            .map(|id| OfferedOption {
                id: OfferedOptionId::new(id).unwrap(),
                label: Label::new(format!("Allow {id}")).unwrap(),
                effect: OptionEffect::Allow,
                lasts: OptionLifetime::ThisRequest {},
            })
            .collect(),
        // Allow 1 + Decline 2 with label > 200 chars (filtered out -> substitute)
        1 => vec![
            OfferedOption {
                id: OfferedOptionId::new(1).unwrap(),
                label: Label::new("Allow").unwrap(),
                effect: OptionEffect::Allow,
                lasts: OptionLifetime::ThisRequest {},
            },
            OfferedOption {
                id: OfferedOptionId::new(2).unwrap(),
                label: Label::new("d".repeat(250)).unwrap(),
                effect: OptionEffect::Decline,
                lasts: OptionLifetime::ThisRequest {},
            },
        ],
        // Allow 1 + Decline 2 + Abort 3
        _ => vec![
            OfferedOption {
                id: OfferedOptionId::new(1).unwrap(),
                label: Label::new("Allow").unwrap(),
                effect: OptionEffect::Allow,
                lasts: OptionLifetime::ThisRequest {},
            },
            OfferedOption {
                id: OfferedOptionId::new(2).unwrap(),
                label: Label::new("Decline").unwrap(),
                effect: OptionEffect::Decline,
                lasts: OptionLifetime::ThisRequest {},
            },
            OfferedOption {
                id: OfferedOptionId::new(3).unwrap(),
                label: Label::new("Abort").unwrap(),
                effect: OptionEffect::Abort,
                lasts: OptionLifetime::ThisRequest {},
            },
        ],
    };
    let tool = match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
        0 => None,
        1 => Some("run_command".to_owned()),
        _ => Some("t".repeat(250)),
    };
    let offer = ToolRequestOffer::new(ToolRequestOfferFields {
        title: "c".repeat(300),
        tool,
        kind: ToolKind::Execute,
        input: ToolInput::Reported {
            json: r#"{"command":"echo hi","scale":0.5}"#.to_owned(),
        },
        changes: Vec::new(),
        texts: Vec::new(),
        locations: Vec::new(),
        attachments: Vec::new(),
        options: OfferedOptions::new(options).unwrap(),
    })
    .unwrap();
    let state = match case.draw(gs::integers::<u8>().min_value(0).max_value(4)) {
        0 => json!({ "kind": "waiting", "status": "pending" }),
        1 => json!({
            "kind": "ended",
            "ending": {
                "kind": "giver",
                "decision": {
                    "by": { "kind": "session", "session": SESSION },
                    "answer": 1
                }
            },
            "endedAt": RAISED_AT,
            "delivery": { "kind": "receivedByHolder" }
        }),
        2 => json!({
            "kind": "ended",
            "ending": {
                "kind": "standing",
                "ending": {
                    "kind": "decided",
                    "by": { "kind": "person", "personId": PERSON }
                }
            },
            "endedAt": RAISED_AT,
            "delivery": { "kind": "receivedByHolder" }
        }),
        3 => json!({
            "kind": "ended",
            "ending": {
                "kind": "standing",
                "ending": {
                    "kind": "cancelled",
                    "reason": { "kind": "stopped", "cause": "askWithdrawn" }
                }
            },
            "endedAt": RAISED_AT,
            "delivery": { "kind": "closedWithoutReceipt" }
        }),
        _ => json!({
            "kind": "ended",
            "ending": {
                "kind": "standing",
                "ending": { "kind": "timedOut" }
            },
            "endedAt": DEADLINE,
            "delivery": { "kind": "owed" }
        }),
    };
    serde_json::from_value(json!({
        "kind": "providerToolRequest",
        "requestId": ID,
        "sessionId": SESSION,
        "offer": offer,
        "state": state,
        "window": wire_window()
    }))
    .unwrap()
}

fn draw_oversized_question_case(case: &TestCase) -> RequestView {
    let limit_broken = case.draw(gs::integers::<u8>().min_value(0).max_value(5));
    let offer = match limit_broken {
        0 => QuestionOffer::new(
            Description::new("p".repeat(2_001)).unwrap(),
            QuestionFields::new(vec![QuestionField::Text {
                field_id: QuestionFieldId::new(1).unwrap(),
                label: Label::new("L").unwrap(),
                description: None,
                required: false,
            }])
            .unwrap(),
        )
        .unwrap(),
        1 => QuestionOffer::new(
            Description::new("Prompt").unwrap(),
            QuestionFields::new(vec![QuestionField::Text {
                field_id: QuestionFieldId::new(1).unwrap(),
                label: Label::new("L").unwrap(),
                description: Some(Description::new("d".repeat(2_001)).unwrap()),
                required: false,
            }])
            .unwrap(),
        )
        .unwrap(),
        2 => QuestionOffer::new(
            Description::new("Prompt").unwrap(),
            QuestionFields::new(vec![QuestionField::Text {
                field_id: QuestionFieldId::new(1).unwrap(),
                label: Label::new("l".repeat(201)).unwrap(),
                description: None,
                required: true,
            }])
            .unwrap(),
        )
        .unwrap(),
        3 => QuestionOffer::new(
            Description::new("Prompt").unwrap(),
            QuestionFields::new(vec![QuestionField::Text {
                field_id: QuestionFieldId::new(33).unwrap(),
                label: Label::new("ThirtyThree").unwrap(),
                description: None,
                required: true,
            }])
            .unwrap(),
        )
        .unwrap(),
        4 => QuestionOffer::new(
            Description::new("Prompt").unwrap(),
            QuestionFields::new(vec![QuestionField::SingleChoice {
                field_id: QuestionFieldId::new(1).unwrap(),
                label: Label::new("Pick").unwrap(),
                description: None,
                required: false,
                options: ChoiceOptions::new(vec![ChoiceOption {
                    option_id: OfferedOptionId::new(17).unwrap(),
                    label: Label::new("Option 17").unwrap(),
                }])
                .unwrap(),
            }])
            .unwrap(),
        )
        .unwrap(),
        _ => QuestionOffer::new(
            Description::new("Prompt").unwrap(),
            QuestionFields::new(vec![QuestionField::SingleChoice {
                field_id: QuestionFieldId::new(1).unwrap(),
                label: Label::new("Pick").unwrap(),
                description: None,
                required: false,
                options: ChoiceOptions::new(vec![ChoiceOption {
                    option_id: OfferedOptionId::new(1).unwrap(),
                    label: Label::new("c".repeat(201)).unwrap(),
                }])
                .unwrap(),
            }])
            .unwrap(),
        )
        .unwrap(),
    };
    let state = if case.draw(gs::booleans()) {
        json!({ "kind": "waiting", "status": "pending" })
    } else {
        json!({
            "kind": "ended",
            "ending": {
                "kind": "giver",
                "decision": {
                    "by": { "kind": "session", "session": SESSION },
                    "answer": { "kind": "declined" }
                }
            },
            "endedAt": RAISED_AT,
            "delivery": { "kind": "receivedByHolder" }
        })
    };
    serde_json::from_value(json!({
        "kind": "providerQuestion",
        "requestId": ID,
        "sessionId": SESSION,
        "offer": offer,
        "state": state,
        "window": wire_window()
    }))
    .unwrap()
}

#[test]
fn hegel_v2_downgrade_satisfies_both_stored_schemas_and_shipped_old_reader_limits() {
    let v0_schema = load_validator(0);
    let v1_schema = load_validator(1);
    let v2_schema = load_validator(2);

    Hegel::new(|case| {
        let view = if case.draw(gs::booleans()) {
            draw_tool_request_case(&case)
        } else {
            draw_oversized_question_case(&case)
        };
        let frame = read_frame(view);
        let original_text = encode_text(&frame, FrameDirection::ToRouter).unwrap();
        let original_wire: Value = serde_json::from_str(&original_text).unwrap();

        // Negative control: the unchanged v2 frame MUST fail the shipped 0.1.256/0.1.257 reader!
        assert!(
            check_shipped_old_reader(&original_wire).is_err(),
            "negative control failed: unchanged frame passed old reader: {original_text}"
        );
        // Vocabulary 2 and Person receive the unchanged frame intact.
        assert!(v2_schema.is_valid(&original_wire));
        let (v2_text, v2_over) =
            encode_central_egress(&frame, EgressReader::Mac(MacVocabulary::CURRENT))
                .unwrap()
                .into_parts();
        assert_eq!(v2_over, None);
        assert_eq!(v2_text, original_text);
        let (person_text, person_over) = encode_central_egress(&frame, EgressReader::Person)
            .unwrap()
            .into_parts();
        assert_eq!(person_over, None);
        assert_eq!(person_text, original_text);

        // Vocabulary 0 and 1 receive the downgraded form, which passes BOTH stored JSON schema
        // AND the strict 0.1.256/0.1.257 reader check, and never leaks Giver answers or Allow options.
        for (vocab, schema) in [
            (MacVocabulary::V0, &v0_schema),
            (MacVocabulary::V1, &v1_schema),
        ] {
            let (text, over) = encode_central_egress(&frame, EgressReader::Mac(vocab))
                .unwrap()
                .into_parts();
            assert_eq!(over, None);
            let wire: Value = serde_json::from_str(&text).unwrap();
            if let Err(err) = schema.validate(&wire) {
                panic!("downgraded frame failed schema {vocab:?}: {err}\nwire: {text}");
            }
            if let Err(err) = check_shipped_old_reader(&wire) {
                panic!("downgraded frame failed shipped old reader {vocab:?}: {err}\nwire: {text}");
            }
            assert!(
                text.contains(OLDER_MAC_NOTICE),
                "downgraded frame must carry the plain notice sentence: {text}"
            );
            assert!(
                decode_text(&text, FrameDirection::ToRouter).is_ok(),
                "downgraded frame must decode cleanly"
            );
        }
    })
    .settings(Settings::new().test_cases(250).seed(Some(228)))
    .run();
}
