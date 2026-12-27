//! Proofs 4 & 5 at the applying-store boundary:
//! - Mid-3rd-page failure rolls back run retirement, session end, and enrollment end cleanly
//!   (leaving the run live), and retrying the same call settles every row.
//! - A stalled settlement page returns `Corrupt` rather than looping.
//! - Cursor-paged `recover_owed_approval_endings` walks 1,000 owed endings (including large
//!   ~100 KiB `ProviderQuestion` answers) in pages of 8, visiting each row once.

use std::collections::BTreeSet;

use approval_request_protocol::{
    Answer, Description, Label, ProviderHolder, QuestionAnswer, QuestionAnswerValue, QuestionField,
    QuestionFieldAnswer, QuestionFieldId, QuestionFields, QuestionOffer, Raise, RaiseReply,
};
use central_storage::{CorruptReason, StoreFailure};
use fleet_approvals::{
    ApprovalApplyFailure, ApprovalDecideInput, ApprovalEnrollmentScope, ApprovalHolderAdmission,
};

use super::{
    approval_store_cases::{fixture_with_owner, raise_and_commit, snapshot},
    fixtures::{key, operation_id, person, provider},
    native_approval_store::ReadCellFault,
};

const OUTSTANDING_SQL: &str = include_str!("../../src/queries/read_outstanding_approval_rows.sql");
const WAITING_SESSION_SQL: &str =
    include_str!("../../src/queries/read_waiting_approval_session_rows.sql");

fn large_question_raise(
    request_key: &fleet_approvals::ApprovalRequestKey,
    requester: &fleet_approvals::ApprovalSession,
    title: &str,
) -> Raise {
    Raise::ProviderQuestion {
        request_id: request_key.request_id.clone(),
        holder: ProviderHolder {
            session_id: requester.session_id.clone(),
            router_run: request_key.run.router_run.clone(),
        },
        offer: QuestionOffer::new(
            Description::new(title).unwrap(),
            QuestionFields::new(vec![QuestionField::Text {
                field_id: QuestionFieldId::new(1).unwrap(),
                label: Label::new("Detailed answer").unwrap(),
                description: None,
                required: true,
            }])
            .unwrap(),
        )
        .unwrap(),
    }
}

#[tokio::test]
async fn retire_run_error_on_third_page_rolls_back_keeps_run_live_and_retry_ends_all() {
    const COUNT: usize = 100; // 13 pages of 8: 12 * 8 + 4
    let (fixture, holder, requester) = fixture_with_owner().await;
    for ordinal in 1..=u16::try_from(COUNT).unwrap() {
        let raise = provider(&key(&holder.run, ordinal), &requester, "Paged retire");
        assert!(matches!(
            raise_and_commit(&fixture, &holder, &raise).await.0,
            RaiseReply::Receipt { .. }
        ));
    }

    let before = snapshot(&fixture).await;
    // 1 run-retire write + 16 rows (pages 1 & 2 of 8) * 3 writes + 4 rows into page 3 * 3 writes.
    let fail_on_third_page = 1 + (16 + 4) * 3;
    let admission = ApprovalHolderAdmission::for_fixture_scope(&holder);
    let (failed, evidence) = fixture
        .apply(Some(fail_on_third_page), async |store| {
            store.retire_approval_run(&admission).await
        })
        .await;
    assert!(
        matches!(
            failed,
            Err(ApprovalApplyFailure::Store(StoreFailure::Unavailable))
        ),
        "expected injected third-page failure, got {failed:?}"
    );
    assert_eq!(evidence.sql_writes.len(), fail_on_third_page);
    assert_eq!(
        snapshot(&fixture).await,
        before,
        "third-page failure must roll back every earlier page"
    );

    // Run is still live: a new 101st request is accepted.
    let extra = provider(&key(&holder.run, 101), &requester, "Still live");
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &extra).await.0,
        RaiseReply::Receipt { .. }
    ));

    // Retrying the same call now ends all 101 requests in one transaction.
    let (retired, evidence) = fixture
        .apply(None, async |store| {
            store.retire_approval_run(&admission).await
        })
        .await;
    assert_eq!(retired.unwrap().reply, Ok(()));
    assert_eq!(evidence.sql_writes.len(), 1 + 3 * (COUNT + 1));
    assert_eq!(
        fixture
            .inspect_rows(
                "SELECT CAST(COUNT(*) AS TEXT) FROM approval_lifecycle_requests \
                 WHERE record_state='waiting'"
            )
            .await,
        ["0"],
    );
    assert_eq!(
        fixture
            .inspect_rows(
                "SELECT CAST(COUNT(*) AS TEXT) FROM approval_lifecycle_requests \
                 WHERE record_state='ended' AND delivery_state='closed_without_receipt'"
            )
            .await,
        [(COUNT + 1).to_string()],
    );
}

#[tokio::test]
async fn end_session_error_on_third_page_rolls_back_and_retry_ends_all() {
    const COUNT: usize = 100;
    let (fixture, holder, requester) = fixture_with_owner().await;
    for ordinal in 1..=u16::try_from(COUNT).unwrap() {
        let raise = provider(&key(&holder.run, ordinal), &requester, "Paged session end");
        assert!(matches!(
            raise_and_commit(&fixture, &holder, &raise).await.0,
            RaiseReply::Receipt { .. }
        ));
    }
    fixture
        .store_session(&holder.organization_id, &requester, None, false)
        .await;

    let before = snapshot(&fixture).await;
    let fail_on_third_page = (16 + 4) * 3;
    let (failed, _) = fixture
        .apply(Some(fail_on_third_page), async |store| {
            store
                .end_approval_session(&holder.organization_id, &requester)
                .await
        })
        .await;
    assert!(matches!(
        failed,
        Err(ApprovalApplyFailure::Store(StoreFailure::Unavailable))
    ));
    assert_eq!(snapshot(&fixture).await, before);

    let (ended, _) = fixture
        .apply(None, async |store| {
            store
                .end_approval_session(&holder.organization_id, &requester)
                .await
        })
        .await;
    let committed = ended.unwrap();
    assert_eq!(committed.ending_offers.len(), COUNT);
    assert_eq!(
        fixture
            .inspect_rows(
                "SELECT CAST(COUNT(*) AS TEXT) FROM approval_lifecycle_requests \
                 WHERE record_state='waiting'"
            )
            .await,
        ["0"],
    );
}

#[tokio::test]
async fn end_enrollment_error_on_third_page_rolls_back_and_retry_ends_all() {
    const COUNT: usize = 100;
    let (fixture, holder, requester) = fixture_with_owner().await;
    for ordinal in 1..=u16::try_from(COUNT).unwrap() {
        let raise = provider(
            &key(&holder.run, ordinal),
            &requester,
            "Paged enrollment end",
        );
        assert!(matches!(
            raise_and_commit(&fixture, &holder, &raise).await.0,
            RaiseReply::Receipt { .. }
        ));
    }
    fixture.store_enrollment(&holder, "ended").await;
    let enrollment = ApprovalEnrollmentScope {
        organization_id: holder.organization_id.clone(),
        enrollment: holder.run.enrollment.clone(),
    };

    let before = snapshot(&fixture).await;
    let fail_on_third_page = 1 + (16 + 4) * 3;
    let (failed, _) = fixture
        .apply(Some(fail_on_third_page), async |store| {
            store.end_approval_enrollment(&enrollment).await
        })
        .await;
    assert!(matches!(
        failed,
        Err(ApprovalApplyFailure::Store(StoreFailure::Unavailable))
    ));
    assert_eq!(snapshot(&fixture).await, before);

    let (ended, _) = fixture
        .apply(None, async |store| {
            store.end_approval_enrollment(&enrollment).await
        })
        .await;
    ended.unwrap();
    assert_eq!(
        fixture
            .inspect_rows(
                "SELECT CAST(COUNT(*) AS TEXT) FROM approval_lifecycle_requests \
                 WHERE record_state='ended' AND delivery_state='closed_without_receipt'"
            )
            .await,
        [COUNT.to_string()],
    );
}

#[tokio::test]
async fn stalled_retirement_or_session_end_page_is_corrupt_not_an_infinite_loop() {
    let (fixture, holder, requester) = fixture_with_owner().await;
    let req = provider(&key(&holder.run, 1), &requester, "Stall check");
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &req).await.0,
        RaiseReply::Receipt { .. }
    ));

    // Tamper the read so the returned row appears already stopped_before_raise (RunRetired is a no-op).
    let retire_fault =
        ReadCellFault::text(OUTSTANDING_SQL, 0, "record_state", "stopped_before_raise");
    let admission = ApprovalHolderAdmission::for_fixture_scope(&holder);
    let (retire_result, _) = fixture
        .apply_with_read_fault(retire_fault, async |store| {
            store.retire_approval_run(&admission).await
        })
        .await;
    assert!(
        matches!(
            &retire_result,
            Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue { .. },
            }))
        ),
        "a stalled retirement page must fail corrupt, got {retire_result:?}"
    );

    fixture
        .store_session(&holder.organization_id, &requester, None, false)
        .await;
    let session_fault = ReadCellFault::text(
        WAITING_SESSION_SQL,
        0,
        "record_state",
        "stopped_before_raise",
    );
    let (session_result, _) = fixture
        .apply_with_read_fault(session_fault, async |store| {
            store
                .end_approval_session(&holder.organization_id, &requester)
                .await
        })
        .await;
    assert!(
        matches!(
            &session_result,
            Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue { .. },
            }))
        ),
        "a stalled session-end page must fail corrupt, got {session_result:?}"
    );
}

#[tokio::test]
async fn recover_owed_endings_pages_1000_including_large_answers_by_cursor_once_each() {
    const TOTAL: usize = 1_000;
    const LARGE_COUNT: usize = 20;
    const LARGE_BYTES: usize = 100 * 1024;

    let (fixture, holder, requester) = fixture_with_owner().await;
    let large_text = "L".repeat(LARGE_BYTES);
    let mut large_ids = BTreeSet::new();
    let admission = ApprovalHolderAdmission::for_fixture_scope(&holder);

    // Seed all 1,000 real owed endings (20 large ~100 KiB ProviderQuestions + 980 small
    // ProviderApprovals) through the production applying store in one setup transaction.
    let (seeded, _) = fixture
        .apply(None, async |store| {
            for ordinal in 1..=u16::try_from(TOTAL).unwrap() {
                let req_key = key(&holder.run, ordinal);
                let is_large = usize::from(ordinal) <= LARGE_COUNT;
                let raise = if is_large {
                    large_question_raise(&req_key, &requester, "Large owed answer")
                } else {
                    provider(&req_key, &requester, "Small owed ending")
                };
                let _ = store.raise_from_holder(&admission, Box::new(raise)).await?;
                let value = if is_large {
                    Answer::Question {
                        answer: QuestionAnswer::answered(vec![QuestionFieldAnswer {
                            field_id: QuestionFieldId::new(1).unwrap(),
                            value: QuestionAnswerValue::Text {
                                value: large_text.clone(),
                            },
                        }])
                        .unwrap(),
                    }
                } else {
                    super::fixtures::answer(1)
                };
                let _ = store
                    .fixture_decide_approval(
                        &holder.organization_id,
                        person(11),
                        ApprovalDecideInput {
                            request_id: req_key.request_id.clone(),
                            operation_id: operation_id(ordinal),
                            value,
                        },
                    )
                    .await?;
            }
            store.recover_owed_approval_endings(&admission, None).await
        })
        .await;
    seeded.unwrap();
    for ordinal in 1..=u16::try_from(LARGE_COUNT).unwrap() {
        large_ids.insert(key(&holder.run, ordinal).request_id);
    }

    let mut cursor = None;
    let mut seen = BTreeSet::new();
    let mut large_seen = 0usize;
    let mut pages = 0usize;
    let mut non_empty_pages = 0usize;
    loop {
        let (applied, _) = fixture
            .apply(None, async |store| {
                store
                    .recover_owed_approval_endings(&admission, cursor.as_ref())
                    .await
            })
            .await;
        let committed = applied.unwrap();
        assert!(
            committed.ending_offers.len() <= 8,
            "one recovery page must hold at most 8 offers, got {}",
            committed.ending_offers.len()
        );
        pages += 1;
        if !committed.ending_offers.is_empty() {
            non_empty_pages += 1;
        }
        for offer in committed.ending_offers {
            let id = offer.request.request_id().clone();
            assert!(
                seen.insert(id.clone()),
                "duplicate owed ending {id} offered across cursor pages"
            );
            if large_ids.contains(&id) {
                match offer.request.ending() {
                    approval_request_protocol::PrivateEnding::ProviderQuestion {
                        ending:
                            approval_request_protocol::HolderEnding::Decided {
                                answer: QuestionAnswer::Answered { fields },
                                ..
                            },
                    } => {
                        let [field] = fields.as_slice() else {
                            panic!("expected 1 field in large answer");
                        };
                        let QuestionAnswerValue::Text { value } = &field.value else {
                            panic!("expected text value in large answer");
                        };
                        assert_eq!(value.len(), LARGE_BYTES);
                        large_seen += 1;
                    }
                    other => panic!("expected large question ending, got {other:?}"),
                }
            }
        }
        cursor = committed.reply.unwrap();
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), TOTAL);
    assert_eq!(large_seen, LARGE_COUNT);
    assert_eq!(non_empty_pages, TOTAL.div_ceil(8));
    assert_eq!(pages, TOTAL / 8 + 1);
}
