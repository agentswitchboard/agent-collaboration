//! V11 row 7: field-by-field offer translation and byte-for-byte reply writeback tests.

use agent_client_protocol::schema::v1::{
    Content, ContentBlock, CreateElicitationRequest, PermissionOption, PermissionOptionId,
    PermissionOptionKind, RequestPermissionOutcome, RequestPermissionRequest, SessionId,
    TextContent, ToolCallContent, ToolCallId, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use approval_request_protocol::{
    DecidedBy, HolderEnding, OfferedOptionId, OptionEffect, OptionLifetime, ProviderCancellation,
    QuestionAnswer, QuestionAnswerValue, QuestionField, QuestionFieldAnswer, QuestionFieldId,
    ToolInput, ToolKind as OfferToolKind,
};
use serde_json::json;
use switchboard_approval_ports::{
    LocalApprovalRefusal, ProviderAskEnding, ProviderAskOffer, ReplyKind, UncarriableAsk,
    UncarriableShape,
};

use super::{
    CursorAskQuestionWire, ReplyTranslationFault, encode_cursor_question_reply, encode_form_reply,
    encode_permission_reply, translate_cursor_question_request, translate_form_request,
    translate_permission_request,
};

fn test_decider() -> DecidedBy {
    DecidedBy::Person {
        person_id: "01900000-0000-7000-8000-000000000099"
            .parse()
            .expect("person id"),
    }
}

#[test]
fn permission_translation_preserves_order_and_marks_always_options_unverified() {
    let tool_call = ToolCallUpdate::new(
        ToolCallId::new("tc-1"),
        ToolCallUpdateFields::new()
            .name("Bash")
            .title("Run ls")
            .kind(ToolKind::Execute)
            .raw_input(json!({"command": "ls -la /tmp"}))
            .content(vec![ToolCallContent::Content(Content::new(
                ContentBlock::Text(TextContent::new("List directory")),
            ))]),
    );
    let request = RequestPermissionRequest::new(
        SessionId::new("sess-1"),
        tool_call,
        vec![
            PermissionOption::new(
                "allow_once_id",
                "Allow once",
                PermissionOptionKind::AllowOnce,
            ),
            PermissionOption::new(
                "allow_always_id",
                "Always allow",
                PermissionOptionKind::AllowAlways,
            ),
            PermissionOption::new(
                "reject_once_id",
                "Reject once",
                PermissionOptionKind::RejectOnce,
            ),
            PermissionOption::new(
                "reject_always_id",
                "Always reject",
                PermissionOptionKind::RejectAlways,
            ),
        ],
    );

    let (offer, table) = translate_permission_request(&request).expect("translatable");
    let ProviderAskOffer::ToolRequest { offer } = offer else {
        panic!("expected ToolRequest");
    };
    assert_eq!(offer.title(), "Run ls");
    assert_eq!(offer.tool(), Some("Bash"));
    assert_eq!(offer.kind(), OfferToolKind::Execute);
    assert_eq!(
        offer.input(),
        &ToolInput::Reported {
            json: serde_json::to_string(&json!({"command": "ls -la /tmp"})).unwrap(),
        }
    );
    assert_eq!(offer.texts(), &["List directory".to_owned()]);
    let opts = offer.options().as_slice();
    assert_eq!(opts.len(), 4);
    assert_eq!(opts[0].id.get(), 1);
    assert_eq!(opts[0].effect, OptionEffect::Allow);
    assert_eq!(opts[0].lasts, OptionLifetime::ThisRequest {});
    assert_eq!(opts[1].id.get(), 2);
    assert_eq!(opts[1].effect, OptionEffect::Allow);
    assert_eq!(opts[1].lasts, OptionLifetime::NotVerified {});
    assert_eq!(opts[2].id.get(), 3);
    assert_eq!(opts[2].effect, OptionEffect::Decline);
    assert_eq!(opts[2].lasts, OptionLifetime::ThisRequest {});
    assert_eq!(opts[3].id.get(), 4);
    assert_eq!(opts[3].effect, OptionEffect::Decline);
    assert_eq!(opts[3].lasts, OptionLifetime::NotVerified {});

    // Decision maps ordinal 2 back to exact agent PermissionOptionId("allow_always_id").
    let selected = encode_permission_reply(
        &table,
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::Decided {
                answer: OfferedOptionId::new(2).expect("ordinal"),
                by: test_decider(),
            },
        }),
    )
    .expect("selected");
    assert_eq!(
        selected.outcome,
        RequestPermissionOutcome::Selected(
            agent_client_protocol::schema::v1::SelectedPermissionOutcome::new(
                PermissionOptionId::new("allow_always_id")
            )
        )
    );

    // Central timeout / cancel / local refusal map to Cancelled.
    for reply in [
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::TimedOut {},
        }),
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::Cancelled {
                reason: ProviderCancellation::RequesterGone {},
            },
        }),
        ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitNotSaved),
    ] {
        let resp = encode_permission_reply(&table, reply).expect("cancelled");
        assert_eq!(resp.outcome, RequestPermissionOutcome::Cancelled);
    }

    // Unknown ordinal is a hard fault, never a fallback.
    let fault = encode_permission_reply(
        &table,
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::Decided {
                answer: OfferedOptionId::new(9).expect("ordinal"),
                by: test_decider(),
            },
        }),
    )
    .expect_err("unknown ordinal must fault");
    assert_eq!(fault, ReplyTranslationFault::UnknownOptionOrdinal);
}

#[test]
fn cursor_question_translation_and_reply_roundtrip_strictly_in_order() {
    let wire: CursorAskQuestionWire = serde_json::from_value(json!({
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
    }))
    .expect("wire");

    let (offer, table) = translate_cursor_question_request(&wire).expect("translatable");
    let ProviderAskOffer::ProviderQuestion { offer } = offer else {
        panic!("expected ProviderQuestion");
    };
    assert_eq!(offer.prompt().as_str(), "Pick deployment");
    assert_eq!(offer.fields().as_slice().len(), 2);
    assert!(matches!(
        offer.fields().as_slice()[0],
        QuestionField::SingleChoice { required: true, .. }
    ));
    assert!(matches!(
        offer.fields().as_slice()[1],
        QuestionField::MultiChoice { required: true, .. }
    ));

    // Answers supplied out of order are written back in exact question order!
    let answered = encode_cursor_question_reply(
        &table,
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::Decided {
                answer: QuestionAnswer::answered(vec![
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
                            selected_option_ids: vec![OfferedOptionId::new(2).expect("staging")],
                        },
                    },
                ])
                .expect("answer"),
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
            ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitNotSaved)
        )
        .expect("cancelled"),
        json!({"outcome": {"outcome": "cancelled"}})
    );

    // Missing required question is a hard fault, never a fallback.
    let missing = encode_cursor_question_reply(
        &table,
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::Decided {
                answer: QuestionAnswer::answered(vec![QuestionFieldAnswer {
                    field_id: QuestionFieldId::new(1).expect("f1"),
                    value: QuestionAnswerValue::SelectedOptions {
                        selected_option_ids: vec![OfferedOptionId::new(1).expect("dev")],
                    },
                }])
                .expect("answer"),
                by: test_decider(),
            },
        }),
    )
    .expect_err("missing field must fault");
    assert_eq!(missing, ReplyTranslationFault::MissingRequiredField);
}

#[test]
fn form_translation_rejects_non_session_number_and_constrained_and_accepts_empty_optional() {
    // 1. Non-session form -> NonSessionForm.
    let non_session: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "requestId": "req-outside",
        "message": "Outside session",
        "requestedSchema": {
            "type": "object",
            "properties": {"note": {"type": "string"}}
        }
    }))
    .expect("valid non-session form request");
    assert_eq!(
        translate_form_request(&non_session).expect_err("non-session"),
        UncarriableAsk::InvalidOffer(UncarriableShape::NonSessionForm)
    );

    // 2. Number field -> NumberField.
    let number_form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-form",
        "message": "Pick retries",
        "requestedSchema": {
            "type": "object",
            "properties": {"retries": {"type": "number"}}
        }
    }))
    .expect("valid number form request");
    assert_eq!(
        translate_form_request(&number_form).expect_err("number field"),
        UncarriableAsk::InvalidOffer(UncarriableShape::NumberField)
    );

    // 3. Constrained string (pattern/length/format) -> ConstrainedField.
    let constrained_form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-form",
        "message": "Enter email",
        "requestedSchema": {
            "type": "object",
            "properties": {"email": {"type": "string", "format": "email"}}
        }
    }))
    .expect("valid constrained form request");
    assert_eq!(
        translate_form_request(&constrained_form).expect_err("constrained field"),
        UncarriableAsk::InvalidOffer(UncarriableShape::ConstrainedField)
    );

    // 4. All-optional supported form: answered with empty content -> {"action":"accept","content":{}}!
    let optional_form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-form",
        "message": "Optional settings",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "flag": {"type": "boolean"},
                "tags": {
                    "type": "array",
                    "items": {
                        "anyOf": [
                            {"const": "fast", "title": "Fast"},
                            {"const": "safe", "title": "Safe"}
                        ]
                    },
                    "minItems": 0,
                    "maxItems": 2
                }
            }
        }
    }))
    .expect("valid optional form request");

    let (session_id, _offer, table) =
        translate_form_request(&optional_form).expect("supported optional form");
    assert_eq!(session_id, "sess-form");

    let empty_accept = encode_form_reply(
        &table,
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::Decided {
                answer: QuestionAnswer::answered(Vec::new()).expect("empty answer"),
                by: test_decider(),
            },
        }),
    )
    .expect("empty accept");
    assert_eq!(empty_accept, json!({"action": "accept", "content": {}}));

    let explicit_decline = encode_form_reply(
        &table,
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::Decided {
                answer: QuestionAnswer::Declined {},
                by: test_decider(),
            },
        }),
    )
    .expect("decline");
    assert_eq!(explicit_decline, json!({"action": "decline"}));

    let cancel = encode_form_reply(
        &table,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::UnknownCentralSession),
    )
    .expect("cancel");
    assert_eq!(cancel, json!({"action": "cancel"}));
}

#[test]
fn long_permission_option_label_is_carried_whole_without_truncation() {
    let long_label = "a".repeat(250);
    let request: RequestPermissionRequest = serde_json::from_value(json!({
        "sessionId": "sess-1",
        "toolCall": {
            "toolCallId": "call-long-label",
            "title": "Run tool",
            "kind": "execute"
        },
        "options": [
            {"optionId": "opt-1", "name": long_label, "kind": "allow_once"},
            {"optionId": "opt-2", "name": "Deny", "kind": "reject_once"}
        ]
    }))
    .expect("valid permission request");

    let (ProviderAskOffer::ToolRequest { offer }, _) =
        translate_permission_request(&request).expect("long label is carried whole")
    else {
        panic!("expected ToolRequest");
    };
    assert_eq!(offer.options().as_slice()[0].label.as_str(), long_label);
}

#[test]
fn endpoint_scoped_attachments_isolate_duplicate_provider_session_ids() {
    use router_clock::ManualClock;
    use std::sync::Arc;
    use switchboard_approval_ports::{
        ApprovalAsk, ApprovalCustodyPort, MacWaitEnded, ReplyHandleUnavailable,
        approval_value_builders,
    };
    use workspace_ids::RequestId;

    use crate::{
        approval_bridge::{AcpApprovalCustodyAttachment, AcpApprovalHarness},
        approval_bridge_support::RecordedUnansweredAsks,
    };

    struct NoopCustody;
    impl ApprovalCustodyPort for NoopCustody {
        fn admit_ask(&self, _ask: ApprovalAsk) {}
        fn wait_ended(&self, _event: MacWaitEnded) {}
        fn reply_handle_unavailable(&self, _observation: ReplyHandleUnavailable) {}
    }

    let (harness_values, _custody_values, owner_values) = approval_value_builders();
    let harness_values = Arc::new(harness_values);
    let harness = Arc::new(AcpApprovalHarness::new(Arc::clone(&harness_values)));
    let clock = Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z".parse().expect("utc"),
    ));
    let root =
        AcpApprovalCustodyAttachment::new(Arc::new(NoopCustody), harness, harness_values, clock);
    let endpoint_a = root.for_endpoint(Arc::new(RecordedUnansweredAsks::default()));
    let endpoint_b = root.for_endpoint(Arc::new(RecordedUnansweredAsks::default()));

    let nonce_a: RequestId = "01900000-0000-7000-8000-00000000a001".parse().expect("id");
    let nonce_b: RequestId = "01900000-0000-7000-8000-00000000b001".parse().expect("id");
    let binding_a = owner_values.allocate_session_binding(nonce_a);
    let binding_b = owner_values.allocate_session_binding(nonce_b);

    endpoint_a.register_local_session_binding("shared-session-id".to_owned(), binding_a.clone());
    endpoint_b.register_local_session_binding("shared-session-id".to_owned(), binding_b.clone());

    assert_eq!(
        endpoint_a.local_session_binding("shared-session-id"),
        Some(binding_a.clone())
    );
    assert_eq!(
        endpoint_b.local_session_binding("shared-session-id"),
        Some(binding_b.clone())
    );
    assert_ne!(binding_a, binding_b);

    // Retiring Endpoint A does not disturb Endpoint B's binding for the same provider session ID.
    endpoint_a.retire_local_session_binding("shared-session-id", &binding_a);
    assert_eq!(endpoint_a.local_session_binding("shared-session-id"), None);
    assert_eq!(
        endpoint_b.local_session_binding("shared-session-id"),
        Some(binding_b)
    );
}

#[test]
fn form_elicitation_keeps_schema_title_and_description_without_duplicating_message() {
    let form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-form",
        "message": "Confirm deployment",
        "requestedSchema": {
            "type": "object",
            "title": "Deploy target",
            "description": "Applies to staging only",
            "properties": {"cluster": {"type": "string"}}
        }
    }))
    .expect("valid form");
    let (_, offer, _) = translate_form_request(&form).expect("translate");
    let ProviderAskOffer::ProviderQuestion { offer } = offer else {
        panic!("expected ProviderQuestion");
    };
    assert_eq!(
        offer.prompt().as_str(),
        "Confirm deployment\nDeploy target\nApplies to staging only"
    );

    let dedup_form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-form",
        "message": "Deploy target: confirm",
        "requestedSchema": {
            "type": "object",
            "title": "Deploy target",
            "description": "Applies to staging only",
            "properties": {"cluster": {"type": "string"}}
        }
    }))
    .expect("valid dedup form");
    let (_, dedup_offer, _) = translate_form_request(&dedup_form).expect("translate");
    let ProviderAskOffer::ProviderQuestion { offer: dedup_offer } = dedup_offer else {
        panic!("expected ProviderQuestion");
    };
    assert_eq!(
        dedup_offer.prompt().as_str(),
        "Deploy target: confirm\nApplies to staging only"
    );
}

#[test]
fn form_choice_options_include_distinct_description_and_answer_by_id() {
    let form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-choices",
        "message": "Pick targets",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "env": {
                    "type": "string",
                    "oneOf": [
                        {"const": "stg", "title": "Staging", "description": "Safe test cluster"},
                        {"const": "prod", "title": "Prod", "description": "Prod"},
                        {"const": "dev", "title": "Dev"}
                    ]
                },
                "regions": {
                    "type": "array",
                    "items": {
                        "anyOf": [
                            {"const": "us", "title": "US East", "description": "Primary region"},
                            {"const": "eu", "title": "EU", "description": "EU"}
                        ]
                    }
                }
            },
            "required": ["env", "regions"]
        }
    }))
    .expect("valid form");

    let (_, offer, table) = translate_form_request(&form).expect("translate");
    let ProviderAskOffer::ProviderQuestion { offer } = offer else {
        panic!("expected ProviderQuestion");
    };
    let fields = offer.fields().as_slice();
    let QuestionField::SingleChoice { options, .. } = &fields[0] else {
        panic!("expected SingleChoice");
    };
    let labels: Vec<&str> = options
        .as_slice()
        .iter()
        .map(|o| o.label.as_str())
        .collect();
    assert_eq!(
        labels,
        vec!["Staging \u{2013} Safe test cluster", "Prod", "Dev"]
    );
    let QuestionField::MultiChoice { selection, .. } = &fields[1] else {
        panic!("expected MultiChoice");
    };
    let multi: Vec<&str> = selection
        .options()
        .iter()
        .map(|o| o.label.as_str())
        .collect();
    assert_eq!(multi, vec!["US East \u{2013} Primary region", "EU"]);

    let pick = |field: u8, opt: u8| QuestionFieldAnswer {
        field_id: QuestionFieldId::new(field).expect("field"),
        value: QuestionAnswerValue::SelectedOptions {
            selected_option_ids: vec![OfferedOptionId::new(opt).expect("opt")],
        },
    };
    let answer = QuestionAnswer::answered(vec![pick(1, 1), pick(2, 1)]).expect("answer");
    let ending = HolderEnding::Decided {
        answer,
        by: test_decider(),
    };
    let reply = encode_form_reply(
        &table,
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion { ending }),
    )
    .expect("encode reply");
    assert_eq!(
        reply,
        json!({"action": "accept", "content": {"env": "stg", "regions": ["us"]}})
    );
}
