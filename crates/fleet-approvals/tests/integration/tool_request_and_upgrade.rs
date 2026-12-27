//! Proof 2 (SQLite store round-trip of `ToolRequestOffer`) and Supplement
//! Proof 2 (decide-below-2 guard at the store).

use approval_request_protocol::{
    Answer, Attachment, AttachmentKind, DecideApprovalAsSessionReply,
    DecideApprovalAsSessionRequest, Description, Label, Location, OfferedOption, OfferedOptionId,
    OfferedOptions, OptionEffect, OptionLifetime, ProposedChange, ProviderHolder, QuestionAnswer,
    QuestionField, QuestionFieldId, QuestionFields, QuestionOffer, Raise,
    ReadApprovalForSessionReply, RetainedOptionStorage, ToolInput, ToolKind, ToolRequestOffer,
    ToolRequestOfferFields,
};
use fleet_approvals::{CallerOfferCompatibility, SessionDecisionApply, SessionReadApply};

use super::{
    approval_atomicity_session::apply_session,
    fixtures::{answer, key, operation_id},
    native_session_approval_fixture::NativeSessionApprovalFixture,
};

fn opt(id: u8, label: &str, effect: OptionEffect, lasts: OptionLifetime) -> OfferedOption {
    OfferedOption {
        id: OfferedOptionId::new(id).unwrap(),
        label: Label::new(label).unwrap(),
        effect,
        lasts,
    }
}

fn tool_raise(
    fixture: &NativeSessionApprovalFixture,
    number: u16,
    options: Vec<OfferedOption>,
) -> Raise {
    let req_key = key(&fixture.holder_scope().run, number);
    Raise::ToolRequest {
        request_id: req_key.request_id,
        holder: ProviderHolder {
            session_id: fixture.requester.session_id.clone(),
            router_run: req_key.run.router_run,
        },
        offer: ToolRequestOffer::new(ToolRequestOfferFields {
            title: format!("Run {}", "x".repeat(4_996)),
            tool: Some("run_command".to_owned()),
            kind: ToolKind::Execute,
            input: ToolInput::Reported {
                json: r#"{"CommandLine":"echo hi","argv":["rm","-rf","a b"],"scale":0.5}"#
                    .to_owned(),
            },
            changes: vec![ProposedChange {
                path: "/tmp/a.txt".to_owned(),
                old_text: Some("old".to_owned()),
                new_text: "new".to_owned(),
            }],
            texts: vec!["Summary text".to_owned()],
            locations: vec![Location {
                path: "/tmp/a.txt".to_owned(),
                line: Some(7),
            }],
            attachments: vec![Attachment {
                kind: AttachmentKind::Resource,
                name: Some("spec.md".to_owned()),
                size: Some(42),
            }],
            options: OfferedOptions::new(options).unwrap(),
        })
        .unwrap(),
    }
}

#[tokio::test]
async fn tool_request_round_trips_through_sqlite_store_and_enforces_person_required() {
    let fixture = NativeSessionApprovalFixture::open().await;
    let raise = tool_raise(
        &fixture,
        10,
        vec![
            opt(
                1,
                "Allow once",
                OptionEffect::Allow,
                OptionLifetime::ThisRequest {},
            ),
            opt(
                2,
                "Always allow",
                OptionEffect::Allow,
                OptionLifetime::KeptUntilChanged {
                    kept: RetainedOptionStorage::AgentRulesFile,
                },
            ),
            opt(
                3,
                "Decline",
                OptionEffect::Decline,
                OptionLifetime::ThisRequest {},
            ),
        ],
    );
    let expected_offer = match &raise {
        Raise::ToolRequest { offer, .. } => offer.clone(),
        _ => panic!("expected ToolRequest"),
    };
    let req_id = raise.request_id().clone();
    fixture.raise_custom(raise).await;

    // Full-vocabulary parent session reads the exact whole ToolRequestOffer back from SQLite.
    let (res, _) = apply_session(&fixture, None, async |store, admitted| {
        store.read_for_session(admitted, &req_id).await
    })
    .await;
    let (proof, (read_apply, _)) = res.unwrap();
    let (SessionReadApply::Applied(reply) | SessionReadApply::Unchanged(reply)) = read_apply;
    let ReadApprovalForSessionReply::Request { view } = reply.take_fixture_reply(&proof).unwrap()
    else {
        panic!("expected Request view");
    };
    assert_eq!(view.provider_tool_request_offer(), Some(&expected_offer));

    // KeptUntilChanged option on ToolRequest MUST require a person even on Full vocabulary!
    let (res, _) = apply_session(&fixture, None, async |store, admitted| {
        store
            .decide_as_session(
                admitted,
                DecideApprovalAsSessionRequest {
                    request_id: req_id.clone(),
                    operation_id: operation_id(11),
                    value: answer(2),
                },
                CallerOfferCompatibility::Full,
            )
            .await
    })
    .await;
    let (_, (applied, _)) = res.unwrap();
    assert!(matches!(applied, SessionDecisionApply::PersonRequired));
}

#[tokio::test]
async fn decide_below_two_refuses_unseen_allow_substitute_and_question_answers_and_keeps_replay() {
    let fixture = NativeSessionApprovalFixture::open().await;

    // Case A: Tool request with 17 Allow options (no Decline/Abort; substitute id = 1 collides
    // with real Allow 1). Every decision over LegacyBeforeV2 must be refused with Invalid and
    // store nothing.
    let seventeen_allows = (1..=17)
        .map(|id| {
            opt(
                id,
                &format!("Allow {id}"),
                OptionEffect::Allow,
                OptionLifetime::ThisRequest {},
            )
        })
        .collect();
    let r_seventeen = tool_raise(&fixture, 20, seventeen_allows);
    let id_seventeen = r_seventeen.request_id().clone();
    fixture.raise_custom(r_seventeen).await;

    for (op_idx, chosen) in [(201, 1u8), (202, 2u8), (203, 17u8), (204, 200u8)] {
        let (res, _) = apply_session(&fixture, None, async |store, admitted| {
            store
                .decide_as_session(
                    admitted,
                    DecideApprovalAsSessionRequest {
                        request_id: id_seventeen.clone(),
                        operation_id: operation_id(op_idx),
                        value: answer(chosen),
                    },
                    CallerOfferCompatibility::LegacyBeforeV2,
                )
                .await
        })
        .await;
        let (proof, (applied, effects)) = res.unwrap();
        assert!(
            matches!(applied, SessionDecisionApply::Invalid(_)),
            "option {chosen} must be refused below v2"
        );
        assert!(effects.release(&proof).unwrap().endings.is_empty());
    }

    // Confirm request is STILL waiting and a v2 (Full) session can decide Allow 1,
    // AND repeating that same operationId over LegacyBeforeV2 replays SavedDecision!
    let replay_op = operation_id(205);
    let (res, _) = apply_session(&fixture, None, async |store, admitted| {
        store
            .decide_as_session(
                admitted,
                DecideApprovalAsSessionRequest {
                    request_id: id_seventeen.clone(),
                    operation_id: replay_op.clone(),
                    value: answer(1),
                },
                CallerOfferCompatibility::Full,
            )
            .await
    })
    .await;
    let (proof, (SessionDecisionApply::Reply(reply), _)) = res.unwrap() else {
        panic!("expected Full v2 session to save Allow 1");
    };
    assert!(matches!(
        reply.take_fixture_reply(&proof).unwrap(),
        DecideApprovalAsSessionReply::SavedDecision { .. }
    ));

    let (res, _) = apply_session(&fixture, None, async |store, admitted| {
        store
            .decide_as_session(
                admitted,
                DecideApprovalAsSessionRequest {
                    request_id: id_seventeen.clone(),
                    operation_id: replay_op.clone(),
                    value: answer(1),
                },
                CallerOfferCompatibility::LegacyBeforeV2,
            )
            .await
    })
    .await;
    let (proof, (SessionDecisionApply::Reply(reply), _)) = res.unwrap() else {
        panic!("expected idempotent replay of saved Allow over LegacyBeforeV2");
    };
    assert!(matches!(
        reply.take_fixture_reply(&proof).unwrap(),
        DecideApprovalAsSessionReply::SavedDecision { .. }
    ));

    // Case B: Tool request with Allow 1 + Decline 2 -> Decline 2 succeeds below v2!
    let r_mixed = tool_raise(
        &fixture,
        21,
        vec![
            opt(
                1,
                "Allow",
                OptionEffect::Allow,
                OptionLifetime::ThisRequest {},
            ),
            opt(
                2,
                "Decline",
                OptionEffect::Decline,
                OptionLifetime::ThisRequest {},
            ),
        ],
    );
    let id_mixed = r_mixed.request_id().clone();
    fixture.raise_custom(r_mixed).await;
    let (res, _) = apply_session(&fixture, None, async |store, admitted| {
        store
            .decide_as_session(
                admitted,
                DecideApprovalAsSessionRequest {
                    request_id: id_mixed.clone(),
                    operation_id: operation_id(210),
                    value: answer(2),
                },
                CallerOfferCompatibility::LegacyBeforeV2,
            )
            .await
    })
    .await;
    let (proof, (SessionDecisionApply::Reply(reply), _)) = res.unwrap() else {
        panic!("expected real Decline to succeed below v2");
    };
    assert!(matches!(
        reply.take_fixture_reply(&proof).unwrap(),
        DecideApprovalAsSessionReply::SavedDecision { .. }
    ));

    // Case C: All-optional oversized question (field.description > 2000) & required field id 33:
    // Answered { fields: [] } is refused below v2, while Declined succeeds!
    for (num, field_id, required) in [(22u16, 1u8, false), (23u16, 33u8, true)] {
        let req_key = key(&fixture.holder_scope().run, num);
        let q_id = req_key.request_id.clone();
        let q_raise = Raise::ProviderQuestion {
            request_id: req_key.request_id,
            holder: ProviderHolder {
                session_id: fixture.requester.session_id.clone(),
                router_run: req_key.run.router_run,
            },
            offer: QuestionOffer::new(
                Description::new("Prompt").unwrap(),
                QuestionFields::new(vec![QuestionField::Text {
                    field_id: QuestionFieldId::new(field_id).unwrap(),
                    label: Label::new("Note").unwrap(),
                    description: Some(Description::new("d".repeat(2_005)).unwrap()),
                    required,
                }])
                .unwrap(),
            )
            .unwrap(),
        };
        fixture.raise_custom(q_raise).await;

        let (res, _) = apply_session(&fixture, None, async |store, admitted| {
            store
                .decide_as_session(
                    admitted,
                    DecideApprovalAsSessionRequest {
                        request_id: q_id.clone(),
                        operation_id: operation_id(220 + num),
                        value: Answer::Question {
                            answer: QuestionAnswer::answered(Vec::new()).unwrap(),
                        },
                    },
                    CallerOfferCompatibility::LegacyBeforeV2,
                )
                .await
        })
        .await;
        let (_, (applied, _)) = res.unwrap();
        assert!(
            matches!(applied, SessionDecisionApply::Invalid(_)),
            "Answered on oversized question (field {field_id}) must be refused below v2"
        );

        let (res, _) = apply_session(&fixture, None, async |store, admitted| {
            store
                .decide_as_session(
                    admitted,
                    DecideApprovalAsSessionRequest {
                        request_id: q_id.clone(),
                        operation_id: operation_id(230 + num),
                        value: Answer::Question {
                            answer: QuestionAnswer::declined(),
                        },
                    },
                    CallerOfferCompatibility::LegacyBeforeV2,
                )
                .await
        })
        .await;
        let (proof, (SessionDecisionApply::Reply(reply), _)) = res.unwrap() else {
            panic!("expected Declined on oversized question to succeed below v2");
        };
        assert!(matches!(
            reply.take_fixture_reply(&proof).unwrap(),
            DecideApprovalAsSessionReply::SavedDecision { .. }
        ));
    }
}
