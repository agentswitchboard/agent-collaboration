//! Delivery reads, reconcile and discard against real stored deliveries. Engine firing
//! creates deliveries in the next slice; these cases seed them through the same repository.
use super::*;
use crate::s4a_delivery_machine::{DeliveryState, WakeDelivery};
use crate::s4a_handoff::{HandoffRequest, TemporaryFailure, WakeOrigin};
use crate::s4a_wake_model::{WakeDeliveryLink, WakeFirstFire};
use workspace_model::s4a_wake_wire::{DeliveryEvidence, WakeDeliveryState};

pub(super) fn delivery_id(number: u16) -> DeliveryId {
    format!("019f0000-0000-7000-8000-0000000d{number:04x}")
        .try_into()
        .unwrap()
}

/// Stores one delivery of `wake_id` in `state`, and makes it the wake's latest when `latest`.
pub(super) async fn seed_delivery(
    connection: &mut SqliteConnection,
    wake_id: &WakeId,
    number: u16,
    state: DeliveryState,
    latest: bool,
) -> DeliveryId {
    let mut tx = lent(connection);
    let mut repository = WakeRepository { tx: &mut tx };
    let wake = repository.wake(wake_id).await.unwrap().unwrap();
    let occurrence = format!("019f0000-0000-7000-8000-0000000c{number:04x}");
    let delivery_id = delivery_id(number);
    let definition = &wake.wake.definition;
    let record = DeliveryRecord {
        delivery: WakeDelivery {
            delivery_id: delivery_id.clone(),
            creator: definition.creator.clone(),
            handoff: HandoffRequest {
                message_id: format!("019f0000-0000-7000-8000-0000000b{number:04x}")
                    .parse()
                    .unwrap(),
                target: definition.message.target.clone(),
                text: definition.message.text.clone(),
                delivery: definition.message.delivery,
                generation_guard: None,
                origin: WakeOrigin {
                    wake_id: wake_id.clone(),
                    occurrence_id: occurrence.clone().try_into().unwrap(),
                },
            },
            state,
        },
        covered_through_at: at(5),
        created_at: at(5),
        updated_at: at(5),
    };
    repository.insert_delivery(&record).await.unwrap();
    if latest {
        let mut next = wake.clone();
        next.wake.first_fire.get_or_insert(WakeFirstFire {
            occurrence_id: occurrence.clone().try_into().unwrap(),
            due_at: at(5),
            fired_at: at(5),
        });
        next.wake.delivery = Some(WakeDeliveryLink {
            delivery_id: delivery_id.clone(),
            occurrence_id: occurrence.try_into().unwrap(),
            covered_through_at: at(5),
            view: record.delivery.state.wake_view(),
        });
        next.latest_change_id = format!("019f0000-0000-7000-8000-0000000e{number:04x}")
            .parse()
            .unwrap();
        next.updated_at = at(5);
        repository.update_wake(&wake, &next).await.unwrap();
    }
    delivery_id
}

/// What the mail owner recorded for one wake message: its state, the Router's refusal and the
/// session's completed hand-over. These are exactly the columns fleet-mail's system receipt
/// settlement writes for a wake (`apply_system_receipt.sql`, `apply_system_seen.sql`); the
/// collaboration-central-tokio case `wake_receipt_settlement` drives that real handler to the
/// same rows, `delivered_arrived_at` left unset.
struct Mail {
    state: &'static str,
    failure_reason: Option<&'static str>,
    seen_completed_at: Option<&'static str>,
}

const fn mail_state(state: &'static str) -> Mail {
    Mail {
        state,
        failure_reason: None,
        seen_completed_at: None,
    }
}

async fn mail(connection: &mut SqliteConnection, number: u16, row: &Mail) {
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut *connection)
        .await
        .unwrap();
    sqlx::query("INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,failure_reason,seen_completed_at,created_at,updated_at,delivery_window_ends_at) VALUES (?,'central',?,'target','wake','check',?,?,?,?,?,?)")
        .bind(format!("019f0000-0000-7000-8000-0000000b{number:04x}"))
        .bind(MACHINE).bind(row.state).bind(row.failure_reason).bind(row.seen_completed_at)
        .bind("2026-12-02T10:05:00.000Z").bind("2026-12-02T10:07:00.000Z").bind("2026-12-03T10:05:00.000Z")
        .execute(&mut *connection).await.unwrap();
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&mut *connection)
        .await
        .unwrap();
}

async fn fired_wake(connection: &mut SqliteConnection, ids: &mut Ids) -> WakeId {
    register(connection, "target", 1).await;
    created_wake(
        run(
            connection,
            ids,
            &as_session("creator"),
            send(1, "target", "check"),
            at(0),
        )
        .await,
    )
}

fn reconcile(id: u16, delivery: &DeliveryId) -> WakeOperation {
    operation(
        json!({"kind": "deliveryReconcile", "operationId": op_id(id), "deliveryId": delivery}),
    )
}

fn discard(id: u16, delivery: &DeliveryId) -> WakeOperation {
    operation(json!({"kind": "deliveryDiscard", "operationId": op_id(id), "deliveryId": delivery}))
}

fn uncertain(attempt: u32) -> DeliveryState {
    DeliveryState::Uncertain {
        attempt,
        discard_on_failure: false,
    }
}

#[tokio::test]
async fn a_reconcile_settles_an_uncertain_delivery_only_from_session_hand_over_evidence() {
    let mut connection = store().await;
    let mut ids = Ids(0);
    let wake_id = fired_wake(&mut connection, &mut ids).await;
    let creator = as_session("creator");
    let unknown = || DeliveryEvidence::NoEvidence {};
    let refused_by = |reason| Mail {
        state: "failed",
        failure_reason: Some(reason),
        seen_completed_at: None,
    };
    let cases = [
        // (c) The Router completed the hand-over: the session accepted it.
        (
            1,
            Some(Mail {
                state: "seen",
                failure_reason: None,
                seen_completed_at: Some("2026-12-02T10:06:30.000Z"),
            }),
            uncertain(1),
            DeliveryEvidence::AcceptedBySession {
                accepted_at: at(6) + chrono::Duration::seconds(30),
            },
            WakeDeliveryState::Accepted,
        ),
        // (a) Inbox custody is the Router's, saved before any session takes the message.
        (
            2,
            Some(mail_state("delivered")),
            uncertain(1),
            unknown(),
            WakeDeliveryState::Uncertain,
        ),
        // (b) An expired offer may have reached the Router with its receipt lost.
        (
            3,
            Some(Mail {
                state: "cancelled",
                failure_reason: Some("expired24Hours"),
                seen_completed_at: None,
            }),
            uncertain(1),
            unknown(),
            WakeDeliveryState::Uncertain,
        ),
        (
            4,
            Some(mail_state("queued")),
            uncertain(1),
            unknown(),
            WakeDeliveryState::Uncertain,
        ),
        // No message at all proves nothing either.
        (
            5,
            None,
            uncertain(1),
            unknown(),
            WakeDeliveryState::Uncertain,
        ),
        // (d) The Router refused for the session: no Router owns it, so it is gone for good.
        (
            6,
            Some(refused_by("unknownSession")),
            uncertain(1),
            DeliveryEvidence::NotDelivered {},
            WakeDeliveryState::NotDelivered,
        ),
        // A refusal a later hand-off may not meet queues the one retry, then retires it.
        (
            7,
            Some(refused_by("cannotSteer")),
            uncertain(1),
            DeliveryEvidence::NotDelivered {},
            WakeDeliveryState::Undispatched,
        ),
        (
            8,
            Some(refused_by("ambiguousSession")),
            uncertain(2),
            DeliveryEvidence::NotDelivered {},
            WakeDeliveryState::NotDelivered,
        ),
    ];
    for (number, stored_mail, state, evidence, settled) in cases {
        if let Some(stored_mail) = &stored_mail {
            mail(&mut connection, number, stored_mail).await;
        }
        let delivery = seed_delivery(&mut connection, &wake_id, number, state, true).await;
        let WakeAnswer::DeliveryReconciled(reconciled) = answer(
            run(
                &mut connection,
                &mut ids,
                &creator,
                reconcile(10 + number, &delivery),
                at(8),
            )
            .await,
        ) else {
            panic!("expected a reconcile");
        };
        assert_eq!(
            (reconciled.evidence(), reconciled.state()),
            (&evidence, settled),
            "case {number}"
        );
        let shown = answer(
            run(
                &mut connection,
                &mut ids,
                &creator,
                operation(json!({"kind": "deliveryShow", "deliveryId": delivery})),
                at(8),
            )
            .await,
        );
        let WakeAnswer::DeliveryShown { delivery: view } = shown else {
            panic!("expected shown")
        };
        assert_eq!(view.state, settled);
        let WakeAnswer::Shown { wake, .. } = answer(
            run(
                &mut connection,
                &mut ids,
                &creator,
                operation(json!({"kind": "show", "wakeId": wake_id})),
                at(8),
            )
            .await,
        ) else {
            panic!("expected shown");
        };
        assert_eq!(
            wake.latest_delivery.unwrap().state,
            settled,
            "the wake follows its latest delivery"
        );
    }
    let accepted = delivery_id(1);
    let again = run(
        &mut connection,
        &mut ids,
        &creator,
        reconcile(30, &accepted),
        at(9),
    )
    .await;
    assert_eq!(
        refused(&again),
        WakeErrorCode::InvalidState,
        "only an uncertain delivery is reconciled"
    );
    let stranger = run(
        &mut connection,
        &mut ids,
        &as_session("stranger"),
        reconcile(31, &delivery_id(4)),
        at(9),
    )
    .await;
    assert_eq!(refused(&stranger), WakeErrorCode::NotAuthorized);
}

#[tokio::test]
async fn a_discard_follows_who_may_give_up_on_the_delivery() {
    let mut connection = store().await;
    let mut ids = Ids(0);
    let wake_id = fired_wake(&mut connection, &mut ids).await;
    let creator = as_session("creator");
    let lost = seed_delivery(&mut connection, &wake_id, 1, uncertain(1), false).await;
    let retired_state = DeliveryState::Retired {
        attempt: 2,
        reason: TemporaryFailure::MachineNotConnected,
    };
    let earlier = seed_delivery(&mut connection, &wake_id, 2, retired_state.clone(), false).await;
    let retired = seed_delivery(&mut connection, &wake_id, 4, retired_state, true).await;
    let WakeAnswer::DeliveryDiscarded {
        possibly_delivered, ..
    } = answer(
        run(
            &mut connection,
            &mut ids,
            &creator,
            discard(21, &lost),
            at(8),
        )
        .await,
    )
    else {
        panic!("expected discarded");
    };
    assert!(
        possibly_delivered,
        "a lost hand-off may already be with the session"
    );
    let by_target = run(
        &mut connection,
        &mut ids,
        &as_session("target"),
        discard(22, &earlier),
        at(8),
    )
    .await;
    assert_eq!(
        refused(&by_target),
        WakeErrorCode::NotAuthorized,
        "the target alone cannot discard a retired delivery"
    );
    let by_creator = run(
        &mut connection,
        &mut ids,
        &creator,
        discard(26, &earlier),
        at(8),
    )
    .await;
    assert_eq!(
        by_creator,
        run(
            &mut connection,
            &mut ids,
            &creator,
            discard(26, &earlier),
            at(8)
        )
        .await
    );
    assert!(matches!(
        answer(by_creator),
        WakeAnswer::DeliveryDiscarded {
            possibly_delivered: false,
            ..
        }
    ));
    let shown = run(
        &mut connection,
        &mut ids,
        &creator,
        operation(json!({"kind": "deliveryShow", "deliveryId": earlier})),
        at(8),
    )
    .await;
    let WakeAnswer::DeliveryShown { delivery } = answer(shown) else {
        panic!("expected the stored delivery");
    };
    assert_eq!(
        delivery.failure_reason,
        Some(workspace_model::s4a_wake_wire::WakeDeliveryFailureReason::Discarded)
    );
    let WakeAnswer::DeliveryDiscarded {
        possibly_delivered, ..
    } = answer(
        run(
            &mut connection,
            &mut ids,
            &owner(),
            discard(23, &retired),
            at(8),
        )
        .await,
    )
    else {
        panic!("expected discarded");
    };
    assert!(!possibly_delivered);
    let pending = seed_delivery(
        &mut connection,
        &wake_id,
        3,
        DeliveryState::Pending { next_attempt: 1 },
        false,
    )
    .await;
    assert_eq!(
        refused(
            &run(
                &mut connection,
                &mut ids,
                &owner(),
                discard(24, &pending),
                at(8)
            )
            .await
        ),
        WakeErrorCode::InvalidState
    );
    let missing = run(
        &mut connection,
        &mut ids,
        &owner(),
        discard(25, &delivery_id(9)),
        at(8),
    )
    .await;
    assert_eq!(refused(&missing), WakeErrorCode::DeliveryNotFound);
}

#[tokio::test]
async fn retired_recovery_cannot_redispatch_superseded_or_uncertain_deliveries() {
    let mut connection = store().await;
    let mut ids = Ids(0);
    let wake_id = fired_wake(&mut connection, &mut ids).await;
    let retired = DeliveryState::Retired {
        attempt: 2,
        reason: TemporaryFailure::MachineNotConnected,
    };
    let old = seed_delivery(&mut connection, &wake_id, 1, retired, false).await;
    let lost = seed_delivery(&mut connection, &wake_id, 2, uncertain(2), true).await;
    let creator = as_session("creator");
    for (id, kind, delivery, expected) in [
        (2, "retryDelivery", &old, WakeErrorCode::DeliverySuperseded),
        (3, "retryDelivery", &lost, WakeErrorCode::InvalidState),
        (4, "discardDelivery", &lost, WakeErrorCode::InvalidState),
    ] {
        let request = operation(json!({
            "kind": kind, "operationId": op_id(id), "deliveryId": delivery,
        }));
        let result = run(&mut connection, &mut ids, &creator, request.clone(), at(10)).await;
        assert_eq!(refused(&result), expected);
        assert_eq!(
            result,
            run(&mut connection, &mut ids, &creator, request, at(11)).await
        );
    }
    // The distinct uncertain-delivery command still works, with its original warning.
    let reply = run(
        &mut connection,
        &mut ids,
        &creator,
        discard(5, &lost),
        at(12),
    )
    .await;
    assert!(matches!(
        answer(reply),
        WakeAnswer::DeliveryDiscarded {
            possibly_delivered: true,
            ..
        }
    ));
}

#[tokio::test]
async fn a_corrupt_wake_row_is_refused_while_healthy_wakes_and_the_timer_lane_carry_on() {
    let mut connection = store().await;
    let mut ids = Ids(0);
    register(&mut connection, "target", 1).await;
    register(&mut connection, "other", 2).await;
    let creator = as_session("creator");
    let healthy = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            send(1, "target", "check"),
            at(0),
        )
        .await,
    );
    let broken = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            send(2, "other", "check"),
            at(0),
        )
        .await,
    );
    sqlx::query("UPDATE automation_wakes SET state='sleeping' WHERE wake_id=?")
        .bind(broken.as_str())
        .execute(&mut connection)
        .await
        .unwrap();
    let mut tx = lent(&mut connection);
    let broken_show = S4aWakeService::in_transaction(&mut tx)
        .execute_fixture(
            &creator,
            operation(json!({"kind": "show", "wakeId": broken})),
            &mut Context {
                now: at(1),
                ids: &mut ids,
            },
        )
        .await;
    assert!(matches!(broken_show, Err(StoreFailure::Corrupt { .. })));
    assert!(matches!(
        answer(
            run(
                &mut connection,
                &mut ids,
                &creator,
                operation(json!({"kind": "show", "wakeId": healthy})),
                at(1)
            )
            .await
        ),
        WakeAnswer::Shown { .. }
    ));
    // A legacy timer wake still reaches the timer lane beside a corrupt S4a row.
    central_engine_test_support::sqlite::wake(
        &mut connection,
        50,
        "active",
        "2026-12-02T10:05:00.000Z",
    )
    .await;
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM wake_due_rows WHERE is_subject=1"
        )
        .await,
        1
    );
}
