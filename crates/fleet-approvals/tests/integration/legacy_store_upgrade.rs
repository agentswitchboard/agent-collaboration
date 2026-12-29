//! Proof 4 (`0.1.257` filled-store upgrade with 300 KiB stored answer and
//! oversized legacy row fallback) plus proof that the largest 4-byte UTF-8
//! `0.1.257` question never skips in `fit_legacy_list_view`.

use approval_request_protocol::{
    Answer, ApprovalDecideReply, ApprovalListFilter, ApprovalListReply, ApprovalReadReply,
    ChoiceOption, ChoiceOptions, DecidedBy, DeliverEndingRequest, Description, Ending, Label,
    MultiChoiceSelection, OLDER_MAC_DESCRIPTION_MAX_CHARACTERS, OLDER_MAC_LABEL_MAX_CHARACTERS,
    OLDER_MAC_MAX_FIELD_ORDINAL, OLDER_MAC_MAX_OPTION_ORDINAL, OfferedOption, OfferedOptionId,
    OfferedOptions, OptionEffect, OptionLifetime, ProviderAnswer, ProviderHolder,
    QUESTION_ANSWER_MAX_BYTES, QuestionAnswer, QuestionAnswerValue, QuestionField,
    QuestionFieldAnswer, QuestionFieldId, QuestionFields, QuestionOffer, Raise,
};
use fleet_approvals::PersonApprovalStoreReply;
use fleet_lent_transaction::CentralTransaction;
use fleet_signin::approval_person_commands::{
    APPROVAL_PAGE_BODY_BUDGET_BYTES, ApprovalDecideRequest, ApprovalListRequest,
    ApprovalPersonOperation, ApprovalReadRequest, PersonApprovalPageLimit,
};
use serde_json::json;

use super::{
    approval_atomicity_person::{apply_person, person_attachment},
    approval_store_cases::{fixture_with_owner, raise_and_commit},
    fixtures::{key, operation_id, person_id, request_id},
};

fn opt(id: u8, label: &str, effect: OptionEffect, lasts: OptionLifetime) -> OfferedOption {
    OfferedOption {
        id: OfferedOptionId::new(id).unwrap(),
        label: Label::new(label).unwrap(),
        effect,
        lasts,
    }
}

#[tokio::test]
async fn filled_0_1_257_store_reads_300k_answer_and_lists_past_oversized_legacy_pair() {
    let (fixture, holder, requester) = fixture_with_owner().await;
    let person = person_attachment(&fixture, &holder).await;

    let ids: Vec<_> = (1..=4).map(|n| key(&holder.run, n)).collect();
    let mut raises = Vec::new();
    for (idx, req_key) in ids.iter().enumerate() {
        let r = if idx == 0 {
            Raise::ProviderApproval {
                request_id: req_key.request_id.clone(),
                holder: ProviderHolder {
                    session_id: requester.session_id.clone(),
                    router_run: req_key.run.router_run.clone(),
                },
                offer: approval_request_protocol::ApprovalOffer::new(
                    approval_request_protocol::Title::new("Legacy approval").unwrap(),
                    Some(Description::new("Clipped description…").unwrap()),
                    Some(approval_request_protocol::Subject::new("Subject…").unwrap()),
                    OfferedOptions::new(vec![opt(
                        1,
                        "Allow",
                        OptionEffect::Allow,
                        OptionLifetime::ThisRequest {},
                    )])
                    .unwrap(),
                )
                .unwrap(),
            }
        } else {
            Raise::ProviderQuestion {
                request_id: req_key.request_id.clone(),
                holder: ProviderHolder {
                    session_id: requester.session_id.clone(),
                    router_run: req_key.run.router_run.clone(),
                },
                offer: QuestionOffer::new(
                    Description::new(format!("Legacy question {idx}")).unwrap(),
                    QuestionFields::new(vec![QuestionField::Text {
                        field_id: QuestionFieldId::new(1).unwrap(),
                        label: Label::new("Answer").unwrap(),
                        description: None,
                        required: true,
                    }])
                    .unwrap(),
                )
                .unwrap(),
            }
        };
        raise_and_commit(&fixture, &holder, &r).await;
        raises.push(r);
    }

    // Decide rows #2 and #3 normally first so every ended column (record_state, ended_at,
    // erase_after_ms, compact_ending_json, decided_operation_id, delivery_state) is authentic,
    // then replace `ending_json` with pre-upgrade 0.1.257 large answers (300 KiB and ~1 MiB).
    let small_answer = Answer::Question {
        answer: QuestionAnswer::answered(vec![QuestionFieldAnswer {
            field_id: QuestionFieldId::new(1).unwrap(),
            value: QuestionAnswerValue::Text {
                value: "seed".to_owned(),
            },
        }])
        .unwrap(),
    };
    for (req, op) in [
        (request_id(2), operation_id(201)),
        (request_id(3), operation_id(202)),
    ] {
        let (res, _) = apply_person(
            &fixture,
            None,
            &person,
            &ApprovalPersonOperation::Decide(ApprovalDecideRequest {
                organization: holder.organization_id.clone(),
                request_id: req,
                operation_id: op,
                answer: small_answer.clone(),
            }),
        )
        .await;
        let (proof, out) = res.unwrap();
        let PersonApprovalStoreReply::Decide(pending) = out.reply else {
            panic!("expected Decide reply");
        };
        assert!(matches!(
            pending.take_fixture_reply(&proof).unwrap(),
            ApprovalDecideReply::SavedDecision { .. }
        ));
    }

    let make_legacy_ending = |raise: &Raise, text: String| -> String {
        let answer: QuestionAnswer = serde_json::from_value(json!({
            "kind": "answered",
            "fields": [{"fieldId": 1, "value": {"kind": "text", "value": text}}]
        }))
        .unwrap();
        let ending = DeliverEndingRequest::from_raise(
            raise,
            Ending::Decided {
                answer: ProviderAnswer::Question { answer },
                by: DecidedBy::Person {
                    person_id: person_id(11),
                },
            },
        )
        .unwrap();
        serde_json::to_string(&ending).unwrap()
    };
    let answer_300k = make_legacy_ending(&raises[1], "k".repeat(300 * 1024));
    let huge_legacy_answer =
        make_legacy_ending(&raises[2], "z".repeat(APPROVAL_PAGE_BODY_BUDGET_BYTES));
    let (seeded, _) = fixture
        .apply_on_loan(None, async |loan, _commit, _ids| {
            for (req, ending_json) in [
                (request_id(2), &answer_300k),
                (request_id(3), &huge_legacy_answer),
            ] {
                sqlx::query(
                    "UPDATE approval_lifecycle_requests
                     SET ending_json = ?1
                     WHERE request_id = ?2",
                )
                .bind(ending_json)
                .bind(req.as_str())
                .execute(loan.executor())
                .await
                .unwrap();
            }
            Ok(())
        })
        .await;
    seeded.unwrap();

    // Read row #2 (300 KiB stored 0.1.257 answer) directly: succeeds cleanly!
    let (res, _) = apply_person(
        &fixture,
        None,
        &person,
        &ApprovalPersonOperation::Read(ApprovalReadRequest {
            organization: holder.organization_id.clone(),
            request_id: request_id(2),
        }),
    )
    .await;
    let (proof, out) = res.unwrap();
    let PersonApprovalStoreReply::Read(pending) = out.reply else {
        panic!("expected Read reply");
    };
    let ApprovalReadReply::Request { view } = (*pending).take_fixture_reply(&proof).unwrap() else {
        panic!("300 KiB stored 0.1.257 row must read cleanly");
    };
    let view_json = serde_json::to_value(&view).unwrap();
    assert_eq!(view_json["kind"], "providerQuestion");
    assert_eq!(view_json["state"]["kind"], "ended");
    assert_eq!(view_json["state"]["ending"]["kind"], "giver");

    // List ALL approvals: row #3 falls back to Standing { Decided { by } } instead of stalling
    // the page, and all 4 rows are returned!
    let (res, _) = apply_person(
        &fixture,
        None,
        &person,
        &ApprovalPersonOperation::List(ApprovalListRequest {
            organization: holder.organization_id.clone(),
            filter: ApprovalListFilter::All,
            cursor: None,
            session_id: None,
            limit: PersonApprovalPageLimit::try_from(20).unwrap(),
        }),
    )
    .await;
    let (proof, out) = res.unwrap();
    let PersonApprovalStoreReply::List(pending) = out.reply else {
        panic!("expected List reply");
    };
    let ApprovalListReply::Page { items, next } = pending.take_fixture_reply(&proof).unwrap();
    assert_eq!(next, None);
    assert_eq!(
        items.len(),
        4,
        "all 4 rows including #1..=#4 must be listed"
    );
    let row3 = items
        .iter()
        .find(|item| item.request_id() == &request_id(3))
        .expect("row #3 present via Standing fallback");
    let row3_json = serde_json::to_value(row3).unwrap();
    assert_eq!(row3_json["kind"], "providerQuestion");
    assert_eq!(row3_json["state"]["kind"], "ended");
    assert_eq!(row3_json["state"]["ending"]["kind"], "standing");
    assert_eq!(row3_json["state"]["ending"]["ending"]["kind"], "decided");

    // New answer > QUESTION_ANSWER_MAX_BYTES on waiting row #4 is refused with Invalid without storing!
    let over_128k: Answer = serde_json::from_value(json!({
        "kind": "question",
        "answer": {
            "kind": "answered",
            "fields": [{"fieldId": 1, "value": {"kind": "text", "value": "n".repeat(QUESTION_ANSWER_MAX_BYTES + 100)}}]
        }
    }))
    .unwrap();
    let (res, _) = apply_person(
        &fixture,
        None,
        &person,
        &ApprovalPersonOperation::Decide(ApprovalDecideRequest {
            organization: holder.organization_id.clone(),
            request_id: request_id(4),
            operation_id: operation_id(401),
            answer: over_128k,
        }),
    )
    .await;
    let (proof, out) = res.unwrap();
    let PersonApprovalStoreReply::Decide(pending) = out.reply else {
        panic!("expected Decide reply");
    };
    assert!(matches!(
        pending.take_fixture_reply(&proof).unwrap(),
        ApprovalDecideReply::Invalid { .. }
    ));
}

#[tokio::test]
async fn largest_4_byte_utf8_0_1_257_question_falls_back_to_standing_and_never_skips() {
    let (fixture, holder, requester) = fixture_with_owner().await;
    let person = person_attachment(&fixture, &holder).await;
    let emoji_label = "🎉".repeat(OLDER_MAC_LABEL_MAX_CHARACTERS);
    let emoji_desc = "🎉".repeat(OLDER_MAC_DESCRIPTION_MAX_CHARACTERS);
    let choices: Vec<ChoiceOption> = (1..=OLDER_MAC_MAX_OPTION_ORDINAL)
        .map(|id| ChoiceOption {
            option_id: OfferedOptionId::new(id).unwrap(),
            label: Label::new(emoji_label.clone()).unwrap(),
        })
        .collect();
    // 31 max MultiChoice fields + 1 max Text field = ~692 KiB of 4-byte UTF-8, plus a 400 KiB
    // legacy giver answer = ~1,092 KiB > APPROVAL_PAGE_BODY_BUDGET_BYTES (1,044,466).
    let mut fields: Vec<QuestionField> = (1..OLDER_MAC_MAX_FIELD_ORDINAL)
        .map(|id| QuestionField::MultiChoice {
            field_id: QuestionFieldId::new(id).unwrap(),
            label: Label::new(emoji_label.clone()).unwrap(),
            description: Some(Description::new(emoji_desc.clone()).unwrap()),
            required: false,
            selection: MultiChoiceSelection::new(
                ChoiceOptions::new(choices.clone()).unwrap(),
                Some(0),
                Some(OLDER_MAC_MAX_OPTION_ORDINAL),
            )
            .unwrap(),
        })
        .collect();
    fields.push(QuestionField::Text {
        field_id: QuestionFieldId::new(OLDER_MAC_MAX_FIELD_ORDINAL).unwrap(),
        label: Label::new(emoji_label).unwrap(),
        description: Some(Description::new(emoji_desc.clone()).unwrap()),
        required: false,
    });
    let max_legacy_question = QuestionOffer::new(
        Description::new(emoji_desc).unwrap(),
        QuestionFields::new(fields).unwrap(),
    )
    .expect("largest 4-byte UTF-8 0.1.257 question fits QUESTION_OFFER_MAX_BYTES");
    let offer_bytes = serde_json::to_vec(&max_legacy_question).unwrap().len();
    assert!(
        offer_bytes > 680_000 && offer_bytes < APPROVAL_PAGE_BODY_BUDGET_BYTES,
        "unexpected max 4-byte UTF-8 0.1.257 question size: {offer_bytes}"
    );

    let req_key = key(&holder.run, 50);
    let raise = Raise::ProviderQuestion {
        request_id: req_key.request_id.clone(),
        holder: ProviderHolder {
            session_id: requester.session_id.clone(),
            router_run: req_key.run.router_run,
        },
        offer: max_legacy_question,
    };
    raise_and_commit(&fixture, &holder, &raise).await;

    let seed_answer = Answer::Question {
        answer: QuestionAnswer::answered(vec![QuestionFieldAnswer {
            field_id: QuestionFieldId::new(OLDER_MAC_MAX_FIELD_ORDINAL).unwrap(),
            value: QuestionAnswerValue::Text {
                value: "seed".to_owned(),
            },
        }])
        .unwrap(),
    };
    let (res, _) = apply_person(
        &fixture,
        None,
        &person,
        &ApprovalPersonOperation::Decide(ApprovalDecideRequest {
            organization: holder.organization_id.clone(),
            request_id: req_key.request_id.clone(),
            operation_id: operation_id(501),
            answer: seed_answer,
        }),
    )
    .await;
    let (proof, out) = res.unwrap();
    let PersonApprovalStoreReply::Decide(pending) = out.reply else {
        panic!("expected Decide reply");
    };
    assert!(matches!(
        pending.take_fixture_reply(&proof).unwrap(),
        ApprovalDecideReply::SavedDecision { .. }
    ));

    let large_answer: QuestionAnswer = serde_json::from_value(json!({
        "kind": "answered",
        "fields": [{"fieldId": 32, "value": {"kind": "text", "value": "a".repeat(400 * 1024)}}]
    }))
    .unwrap();
    let ending_json = serde_json::to_string(
        &DeliverEndingRequest::from_raise(
            &raise,
            Ending::Decided {
                answer: ProviderAnswer::Question {
                    answer: large_answer,
                },
                by: DecidedBy::Person {
                    person_id: person_id(11),
                },
            },
        )
        .unwrap(),
    )
    .unwrap();
    let (seeded, _) = fixture
        .apply_on_loan(None, async |loan, _commit, _ids| {
            sqlx::query(
                "UPDATE approval_lifecycle_requests
                 SET ending_json = ?1
                 WHERE request_id = ?2",
            )
            .bind(&ending_json)
            .bind(req_key.request_id.as_str())
            .execute(loan.executor())
            .await
            .unwrap();
            Ok(())
        })
        .await;
    seeded.unwrap();

    let (res, _) = apply_person(
        &fixture,
        None,
        &person,
        &ApprovalPersonOperation::List(ApprovalListRequest {
            organization: holder.organization_id.clone(),
            filter: ApprovalListFilter::All,
            cursor: None,
            session_id: None,
            limit: PersonApprovalPageLimit::try_from(20).unwrap(),
        }),
    )
    .await;
    let (proof, out) = res.unwrap();
    let PersonApprovalStoreReply::List(pending) = out.reply else {
        panic!("expected List reply");
    };
    let ApprovalListReply::Page { items, next } = pending.take_fixture_reply(&proof).unwrap();
    assert_eq!(next, None);
    assert_eq!(
        items.len(),
        1,
        "largest 0.1.257 question must never be skipped"
    );
    assert_eq!(items[0].request_id(), &req_key.request_id);
    let listed_json = serde_json::to_value(&items[0]).unwrap();
    assert_eq!(listed_json["state"]["ending"]["kind"], "standing");
    assert_eq!(listed_json["state"]["ending"]["ending"]["kind"], "decided");
}

pub(super) async fn assert_individually_oversized_view_fails_people_page_closed() {
    use approval_request_protocol::RaiseReply;
    use fleet_approvals::{
        ApprovalApplyFailure, ApprovalHolderAdmission, ApprovalHolderCommand, ApprovalRefusal,
    };
    let (fixture, holder, requester) = fixture_with_owner().await;
    // Exercise the store directly. These legal 0.1.257 character counts expand under JSON escaping.
    let label = "\u{1}".repeat(200);
    let description = "\u{1}".repeat(2000);
    let options: Vec<_> = (1..=16)
        .map(|id| json!({"optionId":id,"label":label}))
        .collect();
    let fields: Vec<_> = (1..=32)
        .map(|id| {
            json!({
                "kind":"singleChoice","fieldId":id,"label":label,"description":description,
                "required":true,"options":options
            })
        })
        .collect();
    let request = Raise::ProviderQuestion {
        request_id: key(&holder.run, 1).request_id,
        holder: ProviderHolder {
            session_id: requester.session_id.clone(),
            router_run: holder.run.router_run.clone(),
        },
        offer: serde_json::from_value(json!({"prompt":description,"fields":fields})).unwrap(),
    };
    assert!(
        serde_json::to_vec(&request.offer_view()).unwrap().len() > APPROVAL_PAGE_BODY_BUDGET_BYTES
    );
    // T-0228 rejects oversized question offers on fresh raises before they can enter the store.
    let (fresh_result, _) = fixture
        .apply(None, async |store| {
            store
                .apply_holder_command(
                    &ApprovalHolderAdmission::for_fixture_scope(&holder),
                    ApprovalHolderCommand::Raise(Box::new(request.clone())),
                )
                .await
        })
        .await;
    assert!(matches!(
        fresh_result,
        Err(ApprovalApplyFailure::Lifecycle(
            ApprovalRefusal::InvalidInitialRoute
        ))
    ));
    // Simulate a pre-upgrade 0.1.257 row already stored in SQLite with that oversized offer.
    let small_request = Raise::ProviderQuestion {
        request_id: key(&holder.run, 1).request_id,
        holder: ProviderHolder {
            session_id: requester.session_id.clone(),
            router_run: holder.run.router_run.clone(),
        },
        offer: QuestionOffer::new(
            Description::new("Seed").unwrap(),
            QuestionFields::new(vec![QuestionField::Text {
                field_id: QuestionFieldId::new(1).unwrap(),
                label: Label::new("A").unwrap(),
                description: None,
                required: false,
            }])
            .unwrap(),
        )
        .unwrap(),
    };
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &small_request).await.0,
        RaiseReply::Receipt { .. }
    ));
    let legacy_offer_json = serde_json::to_string(&request.offer_view()).unwrap();
    let legacy_digest = request.contents_digest().unwrap();
    let (seeded, _) = fixture
        .apply_on_loan(None, async |loan, _commit, _ids| {
            sqlx::query(
                "UPDATE approval_lifecycle_requests
                 SET offer_json = ?1, contents_digest = ?2
                 WHERE request_id = ?3",
            )
            .bind(&legacy_offer_json)
            .bind(legacy_digest.as_str())
            .bind(request.request_id().as_str())
            .execute(loan.executor())
            .await
            .unwrap();
            Ok(())
        })
        .await;
    seeded.unwrap();
    let attachment = person_attachment(&fixture, &holder).await;
    let command = ApprovalPersonOperation::List(ApprovalListRequest {
        organization: holder.organization_id,
        filter: ApprovalListFilter::All,
        cursor: None,
        session_id: None,
        limit: 1.try_into().unwrap(),
    });
    let (result, _) = apply_person(&fixture, None, &attachment, &command).await;
    assert!(matches!(
        result,
        Err(ApprovalApplyFailure::Store(
            central_storage::StoreFailure::Unavailable
        ))
    ));
}
