//! Unit tests for Finding 2 (empty text / empty selection filling optional defaults)
//! and Finding 3 (JavaScript vs Rust regex dialect portability).

use agent_client_protocol::schema::v1::CreateElicitationRequest;
use approval_request_protocol::{
    DecidedBy, HolderEnding, QuestionAnswer, QuestionAnswerValue, QuestionFieldAnswer,
    QuestionFieldId,
};
use serde_json::json;
use switchboard_approval_ports::{ProviderAskEnding, ReplyKind};

use super::super::{FormReplyOutcome, encode_form_reply, translate_form_request};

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
            answer: QuestionAnswer::answered(fields).expect("valid answer"),
            by: person(),
        },
    })
}

#[test]
fn empty_text_and_empty_selection_fill_optional_defaults_and_keep_empty_without_default() {
    let form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-empty-defaults",
        "message": "Empty answer values",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "a_text_with_def": {"type": "string", "minLength": 2, "default": "ok"},
                "b_text_no_def": {"type": "string"},
                "c_text_bad_def": {"type": "string", "minLength": 2, "default": "x"},
                "d_multi_with_def": {
                    "type": "array",
                    "items": {"type": "string", "enum": ["x", "y"]},
                    "default": ["x"]
                },
                "e_multi_no_def": {
                    "type": "array",
                    "items": {"type": "string", "enum": ["x", "y"]}
                }
            },
            "required": []
        }
    }))
    .expect("valid form");

    let (_, _, table) = translate_form_request(&form).expect("translate");

    let answered = encode_form_reply(
        &table,
        decided(vec![
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(1).expect("f1"),
                value: QuestionAnswerValue::Text {
                    value: String::new(),
                },
            },
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(2).expect("f2"),
                value: QuestionAnswerValue::Text {
                    value: String::new(),
                },
            },
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(4).expect("f4"),
                value: QuestionAnswerValue::SelectedOptions {
                    selected_option_ids: Vec::new(),
                },
            },
            QuestionFieldAnswer {
                field_id: QuestionFieldId::new(5).expect("f5"),
                value: QuestionAnswerValue::SelectedOptions {
                    selected_option_ids: Vec::new(),
                },
            },
        ]),
    )
    .expect("encode");
    assert_eq!(
        answered,
        FormReplyOutcome::Wire(json!({
            "action": "accept",
            "content": {
                "a_text_with_def": "ok",
                "b_text_no_def": "",
                "d_multi_with_def": ["x"],
                "e_multi_no_def": []
            }
        }))
    );

    // Sending "" on a field whose default was suggest-only (invalid) still checks rules.
    let bad_empty = encode_form_reply(
        &table,
        decided(vec![QuestionFieldAnswer {
            field_id: QuestionFieldId::new(3).expect("f3"),
            value: QuestionAnswerValue::Text {
                value: String::new(),
            },
        }]),
    )
    .expect("encode");
    assert!(matches!(bad_empty, FormReplyOutcome::BreaksRule { .. }));
}

#[test]
fn dialect_divergent_patterns_are_left_to_the_agent_while_ascii_patterns_still_check() {
    let cases = [
        ("^\\<.+\\>$", "<a>"),
        ("^\\W+$", "é"),
        ("^[^\\w]+$", "é"),
        ("\\bfoo\\b", "éfoo"),
        ("^\\D+$", "٢"),
        ("^\\d+$", "٢"),
        ("^\\s+$", "\u{00a0}"),
        ("^\\S+$", "é"),
        ("^[a&&b]+$", "a&b"),
        ("^[a--b]+$", "a-b"),
        ("^[a~~b]+$", "a~b"),
        ("^[[a]b]+$", "[a]"),
    ];
    for (pattern, answer) in cases {
        let form: CreateElicitationRequest = serde_json::from_value(json!({
            "mode": "form",
            "sessionId": "sess-pattern-dialect",
            "message": "Pattern dialect check",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "field": {"type": "string", "pattern": pattern}
                },
                "required": ["field"]
            }
        }))
        .expect("valid form");
        let (_, _, table) = translate_form_request(&form).expect("translate");
        let reply = encode_form_reply(
            &table,
            decided(vec![QuestionFieldAnswer {
                field_id: QuestionFieldId::new(1).expect("f1"),
                value: QuestionAnswerValue::Text {
                    value: answer.to_owned(),
                },
            }]),
        )
        .expect("encode");
        assert_eq!(
            reply,
            FormReplyOutcome::Wire(json!({"action": "accept", "content": {"field": answer}})),
            "pattern `{pattern}` with answer `{answer}` must be left to the agent"
        );
    }

    // Ordinary ASCII shorthand pattern with ASCII input is still checked on the Mac.
    let ascii_form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-pattern-ascii",
        "message": "ASCII pattern",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "code": {"type": "string", "pattern": "^\\d{3}$"}
            },
            "required": ["code"]
        }
    }))
    .expect("valid form");
    let (_, _, table) = translate_form_request(&ascii_form).expect("translate");
    assert!(matches!(
        encode_form_reply(
            &table,
            decided(vec![QuestionFieldAnswer {
                field_id: QuestionFieldId::new(1).expect("f1"),
                value: QuestionAnswerValue::Text {
                    value: "abc".to_owned(),
                },
            }]),
        )
        .expect("encode"),
        FormReplyOutcome::BreaksRule { .. }
    ));
    assert_eq!(
        encode_form_reply(
            &table,
            decided(vec![QuestionFieldAnswer {
                field_id: QuestionFieldId::new(1).expect("f1"),
                value: QuestionAnswerValue::Text {
                    value: "123".to_owned(),
                },
            }]),
        )
        .expect("encode"),
        FormReplyOutcome::Wire(json!({"action": "accept", "content": {"code": "123"}}))
    );
}
