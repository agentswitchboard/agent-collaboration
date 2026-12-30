//! Wire proofs over the real `AgentSessionClient` for:
//! - Proof 1: form with number + pattern text enters custody, returns exact JSON number
//!   and text (or reports `AnswerBreaksRule` with the person's words in both carriers),
//!   and never cancels the turn.
//! - Proof 5: unshowable asks across all three kinds (permission, form, Extension question)
//!   tell the agent the true reason in both `ErrorCarriesReason` and `CancelledThenMessage`
//!   carriers, never enter custody, and never cancel the turn.

use std::sync::{Arc, atomic::Ordering};

use acp_client_runtime::{
    NoAnswerCarrier, UnansweredAskKind,
    approval_bridge::{NoAnswerReason, UnansweredAsk, correction_message},
};
use approval_request_protocol::{
    DecidedBy, HolderEnding, QuestionAnswer, QuestionAnswerValue, QuestionField,
    QuestionFieldAnswer, QuestionFieldId, QuestionNumber,
};
use serde_json::{Value, json};
use switchboard_approval_ports::{
    ApprovalHarnessPort, ProviderAskEnding, ProviderAskOffer, ReplyHandoverKind, ReplyKind,
    ReplySubmissionKind,
};

use crate::{
    approval_bridge_support::{OutsideCustody, SESSION, setup_connected_client_of},
    test_behavior::NoAnswerCarrierBehavior,
};

const ERROR_CARRIER: NoAnswerCarrierBehavior = NoAnswerCarrierBehavior {
    permission: NoAnswerCarrier::ErrorCarriesReason,
    question: NoAnswerCarrier::ErrorCarriesReason,
};
const MESSAGE_CARRIER: NoAnswerCarrierBehavior = NoAnswerCarrierBehavior {
    permission: NoAnswerCarrier::CancelledThenMessage,
    question: NoAnswerCarrier::CancelledThenMessage,
};

fn person() -> Result<DecidedBy, Box<dyn std::error::Error>> {
    Ok(DecidedBy::Person {
        person_id: "01900000-0000-7000-8000-000000000099".parse()?,
    })
}

fn port_and_slug_form(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "elicitation/create",
        "params": {
            "mode": "form",
            "sessionId": SESSION,
            "message": "Configure service",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "port": {
                        "type": "integer",
                        "title": "Port",
                        "minimum": 1,
                        "maximum": 65535,
                        "default": 8080
                    },
                    "slug": {
                        "type": "string",
                        "title": "Slug",
                        "minLength": 3,
                        "maxLength": 20,
                        "pattern": "^[a-z]+$"
                    }
                },
                "required": ["port", "slug"]
            }
        }
    })
}

#[tokio::test]
async fn form_with_number_and_pattern_enters_custody_checks_rules_and_never_cancels_turn() {
    for (behavior, error_carrier) in [(ERROR_CARRIER, true), (MESSAGE_CARRIER, false)] {
        let mut fixture =
            setup_connected_client_of(Arc::new(behavior), OutsideCustody::ManagedRefusal).await;
        let lease = fixture
            .client
            .owner_approval_bindings()
            .install(SESSION.to_owned(), fixture.run, fixture.turn, 1)
            .expect("lease");

        // 1. Fitting answer: admitted with rules in field descriptions, returned as JSON number + text.
        fixture.peer.send(port_and_slug_form(501)).await;
        let waits = fixture.custody.wait_admitted(1).await;
        let offer = fixture
            .custody
            .admitted
            .lock()
            .expect("lock")
            .first()
            .expect("admitted")
            .offer()
            .clone();
        let ProviderAskOffer::ProviderQuestion { offer } = offer else {
            panic!("expected ProviderQuestion");
        };
        let fields = offer.fields().as_slice();
        assert!(matches!(fields[0], QuestionField::Number { .. }));
        assert_eq!(
            fields[0].description().map(|d| d.as_str()),
            Some("A whole number.\nBetween 1 and 65535.\nThe agent suggests: 8080.")
        );
        assert!(matches!(fields[1], QuestionField::Text { .. }));
        assert_eq!(
            fields[1].description().map(|d| d.as_str()),
            Some("At least 3 and at most 20 characters.\nMust match: `^[a-z]+$`.")
        );

        let fitting = fixture.harness.submit_started_reply(
            fixture.custody_values.started_reply_submission(
                waits[0].clone(),
                ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
                    ending: HolderEnding::Decided {
                        answer: QuestionAnswer::answered(vec![
                            QuestionFieldAnswer {
                                field_id: QuestionFieldId::new(1).expect("f1"),
                                value: QuestionAnswerValue::Number {
                                    value: QuestionNumber::new("8080").expect("num"),
                                },
                            },
                            QuestionFieldAnswer {
                                field_id: QuestionFieldId::new(2).expect("f2"),
                                value: QuestionAnswerValue::Text {
                                    value: "hello".to_owned(),
                                },
                            },
                        ])
                        .expect("answer"),
                        by: person().expect("person"),
                    },
                }),
            ),
        );
        assert_eq!(
            fitting.kind(),
            ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
        );
        assert_eq!(
            fixture.peer.read().await,
            json!({"jsonrpc":"2.0","id":501,"result":{"action":"accept","content":{"port":8080,"slug":"hello"}}})
        );

        // 2. Rule-breaking answer: agent gets no value, hears the person's answer + rule, turn goes on.
        fixture.peer.send(port_and_slug_form(502)).await;
        let waits = fixture.custody.wait_admitted(2).await;
        let broken = fixture.harness.submit_started_reply(
            fixture.custody_values.started_reply_submission(
                waits[1].clone(),
                ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
                    ending: HolderEnding::Decided {
                        answer: QuestionAnswer::answered(vec![
                            QuestionFieldAnswer {
                                field_id: QuestionFieldId::new(1).expect("f1"),
                                value: QuestionAnswerValue::Number {
                                    value: QuestionNumber::new("99999").expect("num"),
                                },
                            },
                            QuestionFieldAnswer {
                                field_id: QuestionFieldId::new(2).expect("f2"),
                                value: QuestionAnswerValue::Text {
                                    value: "hello".to_owned(),
                                },
                            },
                        ])
                        .expect("answer"),
                        by: person().expect("person"),
                    },
                }),
            ),
        );
        assert_eq!(
            broken.kind(),
            ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
        );
        let wire = fixture.peer.read().await;
        fixture.peer.sync().await;
        assert_eq!(fixture.managed_cancel_calls.load(Ordering::SeqCst), 0);
        if error_carrier {
            assert_eq!(wire["error"]["code"], -32000);
            let msg = wire["error"]["message"].as_str().expect("error message");
            assert!(
                msg.contains("The answer to \"Port\" was 99999. The form allows 1 to 65535."),
                "{msg}"
            );
            assert!(msg.contains("\"Slug\" was \"hello\""), "{msg}");
            assert!(
                msg.contains("Ask again with the rule in the question."),
                "{msg}"
            );
            assert!(fixture.unanswered_asks.ended().is_empty());
        } else {
            assert_eq!(
                wire,
                json!({"jsonrpc":"2.0","id":502,"result":{"action":"cancel"}})
            );
            let ended = fixture.unanswered_asks.ended();
            assert_eq!(ended.len(), 1);
            assert!(matches!(
                &ended[0].reason,
                NoAnswerReason::AnswerBreaksRule { detail }
                    if detail.contains("The answer to \"Port\" was 99999. The form allows 1 to 65535.")
            ));
            let correction = correction_message(&ended, 0);
            assert!(
                correction
                    .contains("The answer to \"Port\" was 99999. The form allows 1 to 65535."),
                "{correction}"
            );
            assert!(
                correction.contains("Ask again with the rule in the question."),
                "{correction}"
            );
        }

        drop(lease);
        fixture.client.shutdown().await;
    }
}

#[tokio::test]
async fn unshowable_asks_of_all_three_kinds_report_true_reason_in_both_carriers_without_cancelling()
{
    for (behavior, error_carrier) in [(ERROR_CARRIER, true), (MESSAGE_CARRIER, false)] {
        let mut fixture =
            setup_connected_client_of(Arc::new(behavior), OutsideCustody::ManagedRefusal).await;
        let lease = fixture
            .client
            .owner_approval_bindings()
            .install(SESSION.to_owned(), fixture.run, fixture.turn, 1)
            .expect("lease");
        fixture
            .peer
            .send(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tool-u1",
                        "title": "Ask",
                        "kind": "other",
                        "status": "pending"
                    }
                }
            }))
            .await;
        fixture.peer.sync().await;

        // 1. Permission with no options.
        fixture
            .peer
            .send(json!({
                "jsonrpc": "2.0",
                "id": 601,
                "method": "session/request_permission",
                "params": {
                    "sessionId": SESSION,
                    "toolCall": {"toolCallId": "tool-u1", "title": "Empty perm", "kind": "execute"},
                    "options": []
                }
            }))
            .await;
        let perm_wire = fixture.peer.read().await;
        if error_carrier {
            assert_eq!(perm_wire["error"]["code"], -32000);
            assert_eq!(
                perm_wire["error"]["message"],
                "This approval request has no options. Nobody was asked. Ask in another way."
            );
        } else {
            assert_eq!(
                perm_wire,
                json!({"jsonrpc":"2.0","id":601,"result":{"outcome":{"outcome":"cancelled"}}})
            );
        }

        // 2. Form with unknown field kind "photo".
        fixture
            .peer
            .send(json!({
                "jsonrpc": "2.0",
                "id": 602,
                "method": "elicitation/create",
                "params": {
                    "mode": "form",
                    "sessionId": SESSION,
                    "message": "Upload photo",
                    "requestedSchema": {
                        "type": "object",
                        "properties": {"avatar": {"type": "photo"}}
                    }
                }
            }))
            .await;
        let form_wire = fixture.peer.read().await;
        if error_carrier {
            assert_eq!(form_wire["error"]["code"], -32000);
            assert_eq!(
                form_wire["error"]["message"],
                "This question has a kind of field that cannot be shown (\"photo\"). Nobody was asked. Ask in another way."
            );
        } else {
            assert_eq!(
                form_wire,
                json!({"jsonrpc":"2.0","id":602,"result":{"action":"cancel"}})
            );
        }

        // 3. Form with no fields.
        fixture
            .peer
            .send(json!({
                "jsonrpc": "2.0",
                "id": 603,
                "method": "elicitation/create",
                "params": {
                    "mode": "form",
                    "sessionId": SESSION,
                    "message": "Empty form",
                    "requestedSchema": {"type": "object", "properties": {}}
                }
            }))
            .await;
        let empty_form_wire = fixture.peer.read().await;
        if error_carrier {
            assert_eq!(empty_form_wire["error"]["code"], -32000);
            assert_eq!(
                empty_form_wire["error"]["message"],
                "This question has no fields. Nobody was asked. Ask in another way."
            );
        } else {
            assert_eq!(
                empty_form_wire,
                json!({"jsonrpc":"2.0","id":603,"result":{"action":"cancel"}})
            );
        }

        // 4. Form with > 255 fields.
        let mut too_many = serde_json::Map::new();
        for idx in 0..256 {
            too_many.insert(format!("f{idx:03}"), json!({"type": "string"}));
        }
        fixture
            .peer
            .send(json!({
                "jsonrpc": "2.0",
                "id": 604,
                "method": "elicitation/create",
                "params": {
                    "mode": "form",
                    "sessionId": SESSION,
                    "message": "Huge form",
                    "requestedSchema": {"type": "object", "properties": Value::Object(too_many)}
                }
            }))
            .await;
        let huge_form_wire = fixture.peer.read().await;
        if error_carrier {
            assert_eq!(huge_form_wire["error"]["code"], -32000);
            assert_eq!(
                huge_form_wire["error"]["message"],
                "This question has 256 fields, more than the 255 that can be shown. Nobody was asked. Ask in another way."
            );
        } else {
            assert_eq!(
                huge_form_wire,
                json!({"jsonrpc":"2.0","id":604,"result":{"action":"cancel"}})
            );
        }

        // 5. Form that belongs to no session (carries error directly since no session exists).
        fixture
            .peer
            .send(json!({
                "jsonrpc": "2.0",
                "id": 605,
                "method": "elicitation/create",
                "params": {
                    "mode": "form",
                    "requestId": "req-no-session",
                    "message": "Detached form",
                    "requestedSchema": {"type": "object", "properties": {"note": {"type": "string"}}}
                }
            }))
            .await;
        let non_session_wire = fixture.peer.read().await;
        assert_eq!(non_session_wire["error"]["code"], -32000);
        assert_eq!(
            non_session_wire["error"]["message"],
            "This question does not belong to a session. Nobody was asked. Ask in another way."
        );

        // 6. Unreadable form (`minimum: 0.5` on an integer field) reports parser reason without
        //    cancelling the turn.
        fixture
            .peer
            .send(json!({
                "jsonrpc": "2.0",
                "id": 607,
                "method": "elicitation/create",
                "params": {
                    "mode": "form",
                    "sessionId": SESSION,
                    "message": "Bad integer bound",
                    "requestedSchema": {
                        "type": "object",
                        "properties": {
                            "port": {"type": "integer", "minimum": 0.5}
                        }
                    }
                }
            }))
            .await;
        let unreadable_wire = fixture.peer.read().await;
        if error_carrier {
            assert_eq!(unreadable_wire["error"]["code"], -32000);
            let msg = unreadable_wire["error"]["message"].as_str().expect("msg");
            assert!(
                msg.starts_with("This question could not be read: field \"port\": ")
                    && msg.contains("0.5")
                    && msg.ends_with(". Nobody was asked. Ask in another way."),
                "{msg}"
            );
        } else {
            assert_eq!(
                unreadable_wire,
                json!({"jsonrpc":"2.0","id":607,"result":{"action":"cancel"}})
            );
        }

        // 7. Extension question with no options.
        fixture
            .peer
            .send(json!({
                "jsonrpc": "2.0",
                "id": 606,
                "method": "test/ask_question",
                "params": {
                    "toolCallId": "tool-u1",
                    "title": "Broken cursor question",
                    "questions": [{
                        "id": "q1",
                        "prompt": "Pick one",
                        "options": [],
                        "allowMultiple": false
                    }]
                }
            }))
            .await;
        let cursor_wire = fixture.peer.read().await;
        if error_carrier {
            assert_eq!(cursor_wire["error"]["code"], -32000);
            assert_eq!(
                cursor_wire["error"]["message"],
                "This question has no options. Nobody was asked. Ask in another way."
            );
        } else {
            assert_eq!(
                cursor_wire,
                json!({"jsonrpc":"2.0","id":606,"result":{"outcome":{"outcome":"cancelled"}}})
            );
        }

        fixture.peer.sync().await;
        assert!(
            fixture.custody.admitted.lock().expect("lock").is_empty(),
            "none of the unshowable asks may enter custody"
        );
        assert_eq!(
            fixture.managed_cancel_calls.load(Ordering::SeqCst),
            0,
            "none of the unshowable asks may cancel the turn"
        );
        if error_carrier {
            assert!(fixture.unanswered_asks.ended().is_empty());
        } else {
            let ended = fixture.unanswered_asks.ended();
            assert_eq!(ended.len(), 6);
            assert_eq!(
                &ended[0..4],
                &[
                    UnansweredAsk {
                        kind: UnansweredAskKind::Permission,
                        title: "Empty perm".to_owned(),
                        reason: NoAnswerReason::CannotShow {
                            kind: UnansweredAskKind::Permission,
                            detail: "has no options".to_owned(),
                        },
                    },
                    UnansweredAsk {
                        kind: UnansweredAskKind::Question,
                        title: "Upload photo".to_owned(),
                        reason: NoAnswerReason::CannotShow {
                            kind: UnansweredAskKind::Question,
                            detail: "has a kind of field that cannot be shown (\"photo\")"
                                .to_owned(),
                        },
                    },
                    UnansweredAsk {
                        kind: UnansweredAskKind::Question,
                        title: "Empty form".to_owned(),
                        reason: NoAnswerReason::CannotShow {
                            kind: UnansweredAskKind::Question,
                            detail: "has no fields".to_owned(),
                        },
                    },
                    UnansweredAsk {
                        kind: UnansweredAskKind::Question,
                        title: "Huge form".to_owned(),
                        reason: NoAnswerReason::CannotShow {
                            kind: UnansweredAskKind::Question,
                            detail: "has 256 fields, more than the 255 that can be shown"
                                .to_owned(),
                        },
                    },
                ]
            );
            assert_eq!(ended[4].kind, UnansweredAskKind::Question);
            assert_eq!(ended[4].title, "Bad integer bound");
            assert!(
                matches!(
                    &ended[4].reason,
                    NoAnswerReason::CannotShow {
                        kind: UnansweredAskKind::Question,
                        detail,
                    } if detail.starts_with("could not be read: field \"port\": ")
                        && detail.contains("0.5")
                ),
                "{:?}",
                ended[4]
            );
            assert_eq!(
                ended[5],
                UnansweredAsk {
                    kind: UnansweredAskKind::Question,
                    title: "Broken cursor question".to_owned(),
                    reason: NoAnswerReason::CannotShow {
                        kind: UnansweredAskKind::Question,
                        detail: "has no options".to_owned(),
                    },
                }
            );
        }

        drop(lease);
        fixture.client.shutdown().await;
    }
}
