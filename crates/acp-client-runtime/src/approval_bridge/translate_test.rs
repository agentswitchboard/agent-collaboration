//! V11 row 7: field-by-field offer translation and byte-for-byte reply writeback tests.

use agent_client_protocol::schema::v1::{
    Content, ContentBlock, CreateElicitationRequest, PermissionOption, PermissionOptionId,
    PermissionOptionKind, RequestPermissionOutcome, RequestPermissionRequest, SessionId,
    TextContent, ToolCallContent, ToolCallId, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use approval_request_protocol::{
    DecidedBy, HolderEnding, OfferedOptionId, OptionEffect, OptionLifetime, ProviderCancellation,
    QuestionAnswer, QuestionAnswerValue, QuestionField, QuestionFieldAnswer, QuestionFieldId,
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
    let ProviderAskOffer::ProviderApproval { offer } = offer else {
        panic!("expected ProviderApproval");
    };
    assert_eq!(offer.title.as_str(), "Run ls");
    assert!(
        offer
            .description
            .as_ref()
            .expect("description")
            .as_str()
            .contains("ls -la /tmp")
    );
    let opts = offer.options.as_slice();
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
        ReplyKind::LocalRefusal(LocalApprovalRefusal::NoRoom),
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
                answer: QuestionAnswer::Answered { fields: Vec::new() },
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
fn overlong_permission_option_label_is_refused_without_silent_truncation() {
    let overlong = "a".repeat(201);
    let request: RequestPermissionRequest = serde_json::from_value(json!({
        "sessionId": "sess-1",
        "toolCall": {
            "toolCallId": "call-overlong",
            "title": "Run tool",
            "kind": "execute"
        },
        "options": [
            {"optionId": "opt-1", "name": overlong, "kind": "allow_once"},
            {"optionId": "opt-2", "name": "Deny", "kind": "reject_once"}
        ]
    }))
    .expect("valid permission request");

    assert_eq!(
        translate_permission_request(&request),
        Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::UnsupportedShape
        ))
    );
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

    use crate::approval_bridge::{AcpApprovalCustodyAttachment, AcpApprovalHarness};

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
    let endpoint_a = root.for_endpoint();
    let endpoint_b = root.for_endpoint();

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
fn permission_translation_refuses_oversized_fields_and_never_carries_provider_tool_call_id() {
    use approval_request_protocol::{
        DESCRIPTION_MAX_CHARACTERS, SUBJECT_MAX_CHARACTERS, TITLE_MAX_CHARACTERS,
    };

    let base_options = || {
        vec![PermissionOption::new(
            PermissionOptionId::new("allow"),
            "Allow once",
            PermissionOptionKind::AllowOnce,
        )]
    };

    // 1. Oversized reviewed title must be refused as InvalidOffer(UnsupportedShape), never truncated.
    let over_title = "T".repeat(TITLE_MAX_CHARACTERS + 1);
    let title_req = RequestPermissionRequest::new(
        SessionId::new("s-title"),
        ToolCallUpdate::new(
            ToolCallId::new("tc-title"),
            ToolCallUpdateFields::new()
                .title(over_title)
                .kind(ToolKind::Execute),
        ),
        base_options(),
    );
    assert_eq!(
        translate_permission_request(&title_req),
        Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::UnsupportedShape
        ))
    );

    // 2. Oversized reviewed description (from content text) must be refused, never truncated.
    let over_desc = "D".repeat(DESCRIPTION_MAX_CHARACTERS + 1);
    let desc_req = RequestPermissionRequest::new(
        SessionId::new("s-desc"),
        ToolCallUpdate::new(
            ToolCallId::new("tc-desc"),
            ToolCallUpdateFields::new()
                .title("Short title")
                .kind(ToolKind::Execute)
                .content(vec![
                    agent_client_protocol::schema::v1::ToolCallContent::Content(
                        agent_client_protocol::schema::v1::Content::new(
                            agent_client_protocol::schema::v1::ContentBlock::Text(
                                agent_client_protocol::schema::v1::TextContent::new(over_desc),
                            ),
                        ),
                    ),
                ]),
        ),
        base_options(),
    );
    assert_eq!(
        translate_permission_request(&desc_req),
        Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::UnsupportedShape
        ))
    );

    // 3. R13: the subject is built from kind and title only, so an oversized subject can only
    // come from an oversized title, which is refused; an oversized provider tool_call_id no longer
    // reaches the subject at all, and is never carried in any offer field.
    let over_id = format!("provider-call-{}", "s".repeat(SUBJECT_MAX_CHARACTERS));
    let over_title_req = RequestPermissionRequest::new(
        SessionId::new("s-subj"),
        ToolCallUpdate::new(
            ToolCallId::new(over_id.clone()),
            ToolCallUpdateFields::new()
                .title("T".repeat(TITLE_MAX_CHARACTERS + 1))
                .kind(ToolKind::Execute),
        ),
        base_options(),
    );
    assert_eq!(
        translate_permission_request(&over_title_req),
        Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::UnsupportedShape
        ))
    );

    let max_title = "T".repeat(TITLE_MAX_CHARACTERS);
    let id_req = RequestPermissionRequest::new(
        SessionId::new("s-subj"),
        ToolCallUpdate::new(
            ToolCallId::new(over_id),
            ToolCallUpdateFields::new()
                .title(max_title.clone())
                .kind(ToolKind::Execute)
                .raw_input(json!({"command": "ls"}))
                .content(vec![ToolCallContent::Content(Content::new(
                    ContentBlock::Text(TextContent::new("List directory")),
                ))]),
        ),
        base_options(),
    );
    let (offer, _table) = translate_permission_request(&id_req).expect("id is not carried");
    let ProviderAskOffer::ProviderApproval { offer } = offer else {
        panic!("expected ProviderApproval");
    };
    let subject = offer.subject.as_ref().expect("subject").as_str();
    assert_eq!(subject, format!("Execute: {max_title}"));
    let description = offer.description.as_ref().expect("description").as_str();
    let mut carried = vec![offer.title.as_str(), description, subject];
    carried.extend(offer.options.as_slice().iter().map(|o| o.label.as_str()));
    for text in carried {
        assert!(!text.contains("provider-call-"), "tool_call_id in {text}");
    }
}
