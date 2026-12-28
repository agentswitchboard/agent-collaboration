//! Proof 4 (borders) and Proof 6 (older Mac compatibility) for ACP form elicitation.

use agent_client_protocol::schema::v1::CreateElicitationRequest;
use approval_request_protocol::{
    DecidedBy, HolderEnding, OLDER_MAC_DESCRIPTION_MAX_CHARACTERS, OLDER_MAC_NOTICE, OfferView,
    QuestionAnswer, QuestionAnswerValue, QuestionField, QuestionFieldAnswer, QuestionFieldId,
    QuestionNumber, older_form,
};
use serde_json::json;
use switchboard_approval_ports::{
    ProviderAskEnding, ProviderAskOffer, ReplyKind, UncarriableAsk, UncarriableShape,
};

use super::{FormReplyOutcome, encode_form_reply, translate_form_request};

fn person() -> DecidedBy {
    DecidedBy::Person {
        person_id: "01900000-0000-7000-8000-000000000099"
            .parse()
            .expect("person id"),
    }
}

fn decided(fields: Vec<QuestionFieldAnswer>) -> ReplyKind {
    ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
        ending: HolderEnding::Decided {
            answer: QuestionAnswer::answered(fields).expect("valid Central answer"),
            by: person(),
        },
    })
}

#[test]
fn border_cases_number_precision_empty_text_four_byte_chars_and_impossible_bounds() {
    // 1. 9007199254740993 exact integer bound and reply, 0.1 exact decimal, -0.0, 40 digits.
    let form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-borders",
        "message": "Borders",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "a_big_int": {
                    "type": "integer",
                    "title": "BigInt",
                    "minimum": 9007199254740993_i64,
                    "maximum": 9007199254740993_i64
                },
                "b_tenth": {
                    "type": "number",
                    "title": "Tenth",
                    "minimum": 0.1,
                    "maximum": 0.1
                },
                "c_zero": {
                    "type": "number",
                    "title": "Zero",
                    "minimum": -0.0,
                    "maximum": 0.0,
                    "default": -0.0
                },
                "d_emoji": {
                    "type": "string",
                    "title": "Emoji",
                    "minLength": 1,
                    "maxLength": 1
                },
                "e_lookahead": {
                    "type": "string",
                    "title": "Lookahead",
                    "pattern": "(?=.*[a-z]).+",
                    "format": "email"
                },
                "f_multi": {
                    "type": "array",
                    "title": "Multi",
                    "items": {"type": "string", "enum": ["one", "two"]},
                    "maxItems": 500
                }
            },
            "required": ["a_big_int", "b_tenth", "c_zero", "d_emoji", "e_lookahead"]
        }
    }))
    .expect("valid border form");

    let (_, offer, table) = translate_form_request(&form).expect("borders form translates");
    let ProviderAskOffer::ProviderQuestion { offer } = offer else {
        panic!("expected ProviderQuestion");
    };
    let fields = offer.fields().as_slice();
    assert_eq!(
        fields[2].description().map(|d| d.as_str()),
        Some("Between 0 and 0.\nThe agent suggests: 0.")
    );
    assert_eq!(
        fields[4].description().map(|d| d.as_str()),
        Some("Must match: `(?=.*[a-z]).+`.\nAn email address.")
    );
    let QuestionField::MultiChoice { selection, .. } = &fields[5] else {
        panic!("expected MultiChoice");
    };
    assert_eq!(selection.counts(), 0..=2);

    // Exact fitting border values (including 4-byte UTF-8 "😀" for length 1..=1 and "-0.0" for 0).
    let fit = encode_form_reply(
        &table,
        decided(vec![
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(1).expect("f1"),
                value: QuestionAnswerValue::Number {
                    value: QuestionNumber::new("9007199254740993").expect("num"),
                },
            },
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(2).expect("f2"),
                value: QuestionAnswerValue::Number {
                    value: QuestionNumber::new("0.1").expect("num"),
                },
            },
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(3).expect("f3"),
                value: QuestionAnswerValue::Number {
                    value: QuestionNumber::new("-0.0").expect("num"),
                },
            },
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(4).expect("f4"),
                value: QuestionAnswerValue::Text {
                    value: "😀".to_owned(),
                },
            },
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(5).expect("f5"),
                value: QuestionAnswerValue::Text {
                    value: "not-an-email-or-pattern-checked".to_owned(),
                },
            },
        ]),
    )
    .expect("encode fit");
    assert_eq!(
        fit,
        FormReplyOutcome::Wire(json!({
            "action": "accept",
            "content": {
                "a_big_int": 9007199254740993_i64,
                "b_tenth": 0.1,
                "c_zero": 0,
                "d_emoji": "😀",
                "e_lookahead": "not-an-email-or-pattern-checked"
            }
        }))
    );

    // Empty text against minLength 1 and 9007199254740992 against min 9007199254740993.
    let broken = encode_form_reply(
        &table,
        decided(vec![
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(1).expect("f1"),
                value: QuestionAnswerValue::Number {
                    value: QuestionNumber::new("9007199254740992").expect("num"),
                },
            },
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(2).expect("f2"),
                value: QuestionAnswerValue::Number {
                    value: QuestionNumber::new("0.1").expect("num"),
                },
            },
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(3).expect("f3"),
                value: QuestionAnswerValue::Number {
                    value: QuestionNumber::new("0").expect("num"),
                },
            },
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(4).expect("f4"),
                value: QuestionAnswerValue::Text {
                    value: String::new(),
                },
            },
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(5).expect("f5"),
                value: QuestionAnswerValue::Text {
                    value: "ok".to_owned(),
                },
            },
        ]),
    )
    .expect("encode broken");
    let FormReplyOutcome::BreaksRule { detail } = broken else {
        panic!("expected BreaksRule, got {broken:?}");
    };
    assert!(detail.contains("9007199254740992"), "{detail}");
    assert!(
        detail.contains("The answer to \"Emoji\" was \"\"."),
        "{detail}"
    );

    // 40-digit integer on unbounded integer field breaks rule instead of rounding.
    let unbounded_int: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-40",
        "message": "Big",
        "requestedSchema": {
            "type": "object",
            "properties": {"n": {"type": "integer", "title": "Huge"}}
        }
    }))
    .expect("form");
    let (_, _, int_table) = translate_form_request(&unbounded_int).expect("translate");
    let forty = "9".repeat(40);
    let forty_outcome = encode_form_reply(
        &int_table,
        decided(vec![QuestionFieldAnswer {
            field_id: QuestionFieldId::new(1).expect("f1"),
            value: QuestionAnswerValue::Number {
                value: QuestionNumber::new(&forty).expect("40 digits"),
            },
        }]),
    )
    .expect("encode 40");
    let FormReplyOutcome::BreaksRule { detail } = forty_outcome else {
        panic!("40-digit integer must not silently round to f64: {forty_outcome:?}");
    };
    assert!(detail.contains(&forty), "{detail}");

    // Minimum above maximum is refused as impossible rule.
    let inverted: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-inv",
        "message": "Bad range",
        "requestedSchema": {
            "type": "object",
            "properties": {"port": {"type": "integer", "minimum": 10, "maximum": 5}}
        }
    }))
    .expect("form");
    assert!(matches!(
        translate_form_request(&inverted),
        Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::ImpossibleRule { .. }
        ))
    ));

    // minItems above available choices is refused as impossible rule.
    let impossible_select: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-sel",
        "message": "Bad select",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "tags": {
                    "type": "array",
                    "items": {"type": "string", "enum": ["a", "b"]},
                    "minItems": 300
                }
            }
        }
    }))
    .expect("form");
    assert!(matches!(
        translate_form_request(&impossible_select),
        Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::ImpossibleRule { .. }
        ))
    ));
}

#[test]
fn older_mac_compatibility_keeps_short_rule_form_and_downgrades_overlong_description() {
    // Fits within OLDER_MAC_DESCRIPTION_MAX_CHARACTERS (2000 chars) -> goes out unchanged.
    let short_form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-old-mac",
        "message": "Configure server",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "port": {
                    "type": "integer",
                    "title": "Port",
                    "description": "TCP listen port",
                    "minimum": 1,
                    "maximum": 65535,
                    "default": 8080
                }
            },
            "required": ["port"]
        }
    }))
    .expect("valid short form");
    let (_, ProviderAskOffer::ProviderQuestion { offer: short_offer }, _) =
        translate_form_request(&short_form).expect("translate short")
    else {
        panic!("expected ProviderQuestion");
    };
    assert_eq!(
        older_form(&OfferView::ProviderQuestion { offer: short_offer }).expect("older_form"),
        None,
        "a rule-bearing form within older-Mac limits goes out unchanged"
    );

    // Base description plus appended rule line exceeds 2000 chars -> gets OLDER_MAC_NOTICE.
    let long_base = "x".repeat(OLDER_MAC_DESCRIPTION_MAX_CHARACTERS - 5);
    let long_form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-old-mac",
        "message": "Configure server",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "port": {
                    "type": "integer",
                    "title": "Port",
                    "description": long_base,
                    "minimum": 1,
                    "maximum": 65535
                }
            },
            "required": ["port"]
        }
    }))
    .expect("valid long form");
    let (_, ProviderAskOffer::ProviderQuestion { offer: long_offer }, _) =
        translate_form_request(&long_form).expect("translate long")
    else {
        panic!("expected ProviderQuestion");
    };
    let adapted = older_form(&OfferView::ProviderQuestion { offer: long_offer })
        .expect("older_form")
        .expect("over-2000-char rule description must downgrade to older-Mac notice");
    let OfferView::ProviderQuestion { offer: adapted } = adapted else {
        panic!("expected ProviderQuestion");
    };
    assert_eq!(adapted.prompt().as_str(), OLDER_MAC_NOTICE);
}

#[test]
fn optional_valid_defaults_fill_empty_fields_while_required_or_invalid_defaults_only_suggest() {
    let form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-defaults",
        "message": "Defaults check",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "a_opt_int": {"type": "integer", "minimum": 1, "maximum": 10, "default": 5},
                "b_opt_num": {"type": "number", "minimum": 0.1, "maximum": 1.0, "default": 0.1},
                "c_opt_text": {"type": "string", "minLength": 2, "pattern": "^[a-z]+$", "default": "ok"},
                "d_opt_bool": {"type": "boolean", "default": true},
                "e_opt_choice": {"type": "string", "enum": ["a", "b"], "default": "b"},
                "f_opt_multi": {
                    "type": "array",
                    "items": {"type": "string", "enum": ["x", "y"]},
                    "minItems": 1,
                    "default": ["x"]
                },
                "g_req_int": {"type": "integer", "default": 7},
                "h_bad_int": {"type": "integer", "maximum": 10, "default": 99},
                "i_bad_choice": {"type": "string", "enum": ["a", "b"], "default": "ghost"},
                "j_bad_multi": {
                    "type": "array",
                    "items": {"type": "string", "enum": ["x", "y"]},
                    "minItems": 2,
                    "default": ["x"]
                }
            },
            "required": ["g_req_int"]
        }
    }))
    .expect("valid form");

    let (_, ProviderAskOffer::ProviderQuestion { offer }, table) =
        translate_form_request(&form).expect("translate")
    else {
        panic!("expected ProviderQuestion");
    };
    let fields = offer.fields().as_slice();
    for field in &fields[0..6] {
        let desc = field.description().map(|d| d.as_str()).unwrap_or("");
        assert!(desc.contains("If you leave it empty:"), "{desc}");
        assert!(!desc.contains("The agent suggests:"), "{desc}");
    }
    for field in &fields[6..10] {
        let desc = field.description().map(|d| d.as_str()).unwrap_or("");
        assert!(desc.contains("The agent suggests:"), "{desc}");
        assert!(!desc.contains("If you leave it empty:"), "{desc}");
    }

    // Answer only the required field `g_req_int` (ordinal 7); every valid optional default fills,
    // and every invalid optional default is omitted.
    let answered = encode_form_reply(
        &table,
        decided(vec![QuestionFieldAnswer {
            field_id: QuestionFieldId::new(7).expect("f7"),
            value: QuestionAnswerValue::Number {
                value: QuestionNumber::new("4").expect("num"),
            },
        }]),
    )
    .expect("encode");
    assert_eq!(
        answered,
        FormReplyOutcome::Wire(json!({
            "action": "accept",
            "content": {
                "a_opt_int": 5,
                "b_opt_num": 0.1,
                "c_opt_text": "ok",
                "d_opt_bool": true,
                "e_opt_choice": "b",
                "f_opt_multi": ["x"],
                "g_req_int": 4
            }
        }))
    );

    // Declined and cancelled stay without content even when defaults exist.
    assert_eq!(
        encode_form_reply(
            &table,
            ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
                ending: HolderEnding::Decided {
                    answer: QuestionAnswer::Declined {},
                    by: person(),
                },
            }),
        )
        .expect("decline"),
        FormReplyOutcome::Wire(json!({"action": "decline"}))
    );
    assert_eq!(
        encode_form_reply(
            &table,
            ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
                ending: HolderEnding::TimedOut {},
            }),
        )
        .expect("cancel"),
        FormReplyOutcome::Wire(json!({"action": "cancel"}))
    );
}
