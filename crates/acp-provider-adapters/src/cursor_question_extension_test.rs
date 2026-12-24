use super::cursor_answer;
use session_event_model::QuestionResponse;

#[test]
fn cursor_decline_cancel_and_empty_answer_remain_distinct() {
    assert_eq!(
        cursor_answer(QuestionResponse::Declined, &[]),
        serde_json::json!({"outcome":{"outcome":"skipped"}})
    );
    assert_eq!(
        cursor_answer(QuestionResponse::Cancelled, &[]),
        serde_json::json!({"outcome":{"outcome":"cancelled"}})
    );
    assert_eq!(
        cursor_answer(
            QuestionResponse::Answered {
                content: Default::default()
            },
            &[]
        ),
        serde_json::json!({"outcome":{"outcome":"skipped"}})
    );
}

use super::*;
use acp_client_runtime::approval_bridge::{
    ReplyTranslationFault, translate_question_reply, translate_question_request,
};
use approval_request_protocol::{
    DecidedBy, HolderEnding, OfferedOptionId, QuestionAnswer, QuestionAnswerValue, QuestionField,
    QuestionFieldAnswer, QuestionFieldId,
};
use switchboard_approval_ports::LocalApprovalRefusal;
use switchboard_approval_ports::{ProviderAskEnding, ProviderAskOffer, ReplyKind};
fn test_decider() -> DecidedBy {
    DecidedBy::Person {
        person_id: "01900000-0000-7000-8000-000000000099"
            .parse()
            .expect("person id"),
    }
}

#[test]
fn cursor_question_translation_and_reply_roundtrip_strictly_in_order() {
    let wire = json!({
        "toolCallId": "tool-q1",
        "title": "Pick deployment",
        "questions": [
            {
                "id": "env",
                "prompt": "Target environment?",
                "options": [
                    {"id": "dev", "label": "Dev"},
                    {"id": "staging", "label": "Staging"}
                ],
                "allowMultiple": false
            },
            {
                "id": "regions",
                "prompt": "Regions?",
                "options": [
                    {"id": "us", "label": "US"},
                    {"id": "eu", "label": "EU"}
                ],
                "allowMultiple": true
            }
        ]
    });

    let extension = crate::CursorAcpBehavior
        .decode_request(&wire)
        .expect("wire");
    assert_eq!(extension.tool_call_id, "tool-q1");
    let question = extension.request.expect("valid neutral question");
    let (offer, table) = translate_question_request(&question).expect("translatable");
    let encode_cursor_question_reply =
        |table: &acp_client_runtime::approval_bridge::QuestionReplyTable, reply| {
            translate_question_reply(table, reply).map(|answer| extension.encoder.encode(answer))
        };
    let ProviderAskOffer::ProviderQuestion { offer } = offer else {
        panic!("expected ProviderQuestion");
    };
    assert_eq!(offer.prompt.as_str(), "Pick deployment");
    assert_eq!(offer.fields.as_slice().len(), 2);
    assert!(matches!(
        offer.fields.as_slice()[0],
        QuestionField::SingleChoice { required: true, .. }
    ));
    assert!(matches!(
        offer.fields.as_slice()[1],
        QuestionField::MultiChoice { required: true, .. }
    ));

    // Answers supplied out of order are written back in exact question order!
    let answered = encode_cursor_question_reply(
        &table,
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::Decided {
                answer: QuestionAnswer::Answered {
                    fields: vec![
                        QuestionFieldAnswer {
                            field_id: QuestionFieldId::new(2).expect("f2"),
                            value: QuestionAnswerValue::SelectedOptions {
                                selected_option_ids: vec![
                                    OfferedOptionId::new(2).expect("eu"),
                                    OfferedOptionId::new(1).expect("us"),
                                ],
                            },
                        },
                        QuestionFieldAnswer {
                            field_id: QuestionFieldId::new(1).expect("f1"),
                            value: QuestionAnswerValue::SelectedOptions {
                                selected_option_ids: vec![
                                    OfferedOptionId::new(2).expect("staging"),
                                ],
                            },
                        },
                    ],
                },
                by: test_decider(),
            },
        }),
    )
    .expect("answered");
    assert_eq!(
        answered,
        json!({
            "outcome": {
                "outcome": "answered",
                "answers": [
                    {"questionId": "env", "selectedOptionIds": ["staging"]},
                    {"questionId": "regions", "selectedOptionIds": ["eu", "us"]}
                ]
            }
        })
    );

    // Declined -> skipped; Cancelled -> cancelled.
    assert_eq!(
        encode_cursor_question_reply(
            &table,
            ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
                ending: HolderEnding::Decided {
                    answer: QuestionAnswer::Declined {},
                    by: test_decider(),
                },
            }),
        )
        .expect("declined"),
        json!({"outcome": {"outcome": "skipped"}})
    );
    assert_eq!(
        encode_cursor_question_reply(
            &table,
            ReplyKind::LocalRefusal(LocalApprovalRefusal::NoRoom)
        )
        .expect("cancelled"),
        json!({"outcome": {"outcome": "cancelled"}})
    );

    // Missing required question is a hard fault, never a fallback.
    let missing = encode_cursor_question_reply(
        &table,
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::Decided {
                answer: QuestionAnswer::Answered {
                    fields: vec![QuestionFieldAnswer {
                        field_id: QuestionFieldId::new(1).expect("f1"),
                        value: QuestionAnswerValue::SelectedOptions {
                            selected_option_ids: vec![OfferedOptionId::new(1).expect("dev")],
                        },
                    }],
                },
                by: test_decider(),
            },
        }),
    )
    .expect_err("missing field must fault");
    assert_eq!(missing, ReplyTranslationFault::MissingRequiredField);
}

#[test]
fn empty_multiple_choice_is_an_answer_instead_of_a_skip() {
    let extension=crate::CursorAcpBehavior.decode_request(&json!({"toolCallId":"tool","questions":[{"id":"q","prompt":"Pick any","allowMultiple":true,"options":[{"id":"a","label":"A"}]}]})).unwrap();
    let (_, table) = translate_question_request(&extension.request.unwrap()).unwrap();
    let answer = translate_question_reply(
        &table,
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::Decided {
                answer: QuestionAnswer::Answered {
                    fields: vec![QuestionFieldAnswer {
                        field_id: QuestionFieldId::new(1).unwrap(),
                        value: QuestionAnswerValue::SelectedOptions {
                            selected_option_ids: vec![],
                        },
                    }],
                },
                by: test_decider(),
            },
        }),
    )
    .unwrap();
    assert_eq!(
        extension.encoder.encode(answer),
        json!({"outcome":{"outcome":"answered","answers":[{"questionId":"q","selectedOptionIds":[]}]}})
    );
}
