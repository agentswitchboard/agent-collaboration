//! A delivery whose offer can no longer answer it on its own. At the offer's window end, the
//! delivery's own due row expires an offer Central's expiry never reached and settles the
//! delivery in the same commit, charging nothing. A delivery the Router holds whose hand-over
//! never came back is made uncertain by a reconcile, and the Router's later hand-over or
//! refusal is still recorded for the next reconcile to read.
use super::*;
use workspace_model::central_mail::MessageRefusal;

/// A connected live target whose one-shot wake has fired: the delivery and its offer.
async fn fired(
    fixture: &Fixture,
    central: &Runtime,
    number: u32,
) -> (SessionRef, WakeId, String, MessageId, Timestamp) {
    let target = session(&fixture.caller);
    register_live(central, &target, 1).await;
    let due = due_mark(fixture.clock.utc_now());
    let wake_id = send_once(central, &target, number, due).await;
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    let (delivery_id, _, _, message) = delivery(central, &wake_id).await;
    (target, wake_id, delivery_id, message, due)
}

/// The fired wake's offer, taken into the Router's custody.
async fn held(
    fixture: &Fixture,
    central: &Runtime,
    number: u32,
) -> (SessionRef, WakeId, String, MessageId) {
    let (target, wake_id, delivery_id, message, due) = fired(fixture, central, number).await;
    let custody = receipt(
        fixture,
        central,
        &message,
        ReceiptKind::Delivered { arrived_at: due },
    )
    .await;
    assert_eq!(custody, MailReceiptSettlement::Applied);
    (target, wake_id, delivery_id, message)
}

async fn reconcile(
    central: &Runtime,
    target: &SessionRef,
    delivery_id: &str,
    number: u32,
) -> (DeliveryEvidence, WakeDeliveryState) {
    let reconciled = command(
        central,
        target,
        json!({
            "kind": "deliveryReconcile", "operationId": operation_id(number), "deliveryId": delivery_id,
        }),
    )
    .await;
    let WakeAnswer::DeliveryReconciled(reconciliation) = reconciled else {
        panic!("expected a reconciliation, got {reconciled:?}");
    };
    (reconciliation.evidence().clone(), reconciliation.state())
}

#[tokio::test]
async fn at_its_window_end_an_offer_central_never_expired_is_expired_with_its_delivery() {
    // Arrange: the offer's own expiry entry is gone, so Central's expiry never runs for it.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let _link = connect(&fixture).await;
    let (_, wake_id, delivery_id, message, due) = fired(&fixture, &central, 80).await;
    raw(
        &central,
        "DELETE FROM engine_due_entries WHERE work_kind='system_message_expiry' AND subject_key=?",
        vec![text(&message)],
    )
    .await;

    // Act: the alarm at the offer's window end.
    fixture.set_utc(due + chrono::Duration::hours(24)).await;
    central.after_event().await.unwrap();

    // Assert: the offer expired, its delivery is uncertain with nothing left due, and no
    // failure was charged to the delivery.
    assert_eq!(
        mail_state(&central, &message).await,
        [vec![
            text("wake"),
            text("cancelled"),
            text("expired24Hours")
        ]]
    );
    let (_, state, ..) = delivery(&central, &wake_id).await;
    assert_eq!(state, "uncertain");
    assert!(delivery_due(&central, &delivery_id).await.is_empty());
    let expiry = rows(
        &central,
        "SELECT COUNT(*) FROM engine_due_entries WHERE work_kind='system_message_expiry' AND subject_key=?",
        vec![text(&message)],
    )
    .await;
    assert_eq!(number(&expiry[0][0]), 0);
    let charged = rows(
        &central,
        "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='s4a_wake_delivery'",
        vec![],
    )
    .await;
    assert_eq!(number(&charged[0][0]), 0);
    fixture.host.close().await;
}

#[tokio::test]
async fn a_reconcile_makes_a_held_delivery_uncertain_and_a_discard_says_it_may_have_arrived() {
    // Arrange
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let _link = connect(&fixture).await;
    let (target, wake_id, delivery_id, _) = held(&fixture, &central, 81).await;

    // Act
    let reconciled = reconcile(&central, &target, &delivery_id, 82).await;
    let (_, promoted, ..) = delivery(&central, &wake_id).await;
    let discarded = command(
        &central,
        &target,
        json!({
            "kind": "deliveryDiscard", "operationId": operation_id(83), "deliveryId": delivery_id,
        }),
    )
    .await;

    // Assert
    assert_eq!(
        reconciled,
        (
            DeliveryEvidence::NoEvidence {},
            WakeDeliveryState::Uncertain
        )
    );
    assert_eq!(promoted, "uncertain");
    assert!(
        matches!(
            discarded,
            WakeAnswer::DeliveryDiscarded {
                possibly_delivered: true,
                ..
            }
        ),
        "{discarded:?}"
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn a_hand_over_after_the_promotion_is_recorded_and_a_reconcile_accepts_it() {
    // Arrange: the reconcile made the held delivery uncertain.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let _link = connect(&fixture).await;
    let (target, wake_id, delivery_id, message) = held(&fixture, &central, 84).await;
    let _ = reconcile(&central, &target, &delivery_id, 85).await;
    let completed_at = minutes(fixture.clock.utc_now(), 1);

    // Act: the Router's hand-over arrives; then the owner reconciles again.
    let hand_over = receipt(
        &fixture,
        &central,
        &message,
        ReceiptKind::Seen { completed_at },
    )
    .await;
    let reconciled = reconcile(&central, &target, &delivery_id, 86).await;

    // Assert
    assert_eq!(hand_over, MailReceiptSettlement::Applied);
    assert_eq!(
        mail_state(&central, &message).await,
        [vec![text("wake"), text("seen"), SqlValue::Null]]
    );
    assert_eq!(
        reconciled,
        (
            DeliveryEvidence::AcceptedBySession {
                accepted_at: completed_at
            },
            WakeDeliveryState::Accepted
        )
    );
    let (_, state, ..) = delivery(&central, &wake_id).await;
    assert_eq!(state, "accepted");
    fixture.host.close().await;
}

#[tokio::test]
async fn a_refusal_after_the_promotion_is_recorded_and_a_reconcile_settles_it_not_delivered() {
    // Arrange: the reconcile made the held delivery uncertain.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let _link = connect(&fixture).await;
    let (target, wake_id, delivery_id, message) = held(&fixture, &central, 87).await;
    let _ = reconcile(&central, &target, &delivery_id, 88).await;

    // Act: the Router refuses the message it holds; then the owner reconciles again.
    let refusal = receipt(
        &fixture,
        &central,
        &message,
        retry_and_isolation::refused(MessageRefusal::UnknownSession),
    )
    .await;
    let reconciled = reconcile(&central, &target, &delivery_id, 89).await;

    // Assert
    assert_eq!(refusal, MailReceiptSettlement::Applied);
    assert_eq!(
        mail_state(&central, &message).await,
        [vec![text("wake"), text("failed"), text("unknownSession")]]
    );
    assert_eq!(
        reconciled,
        (
            DeliveryEvidence::NotDelivered {},
            WakeDeliveryState::NotDelivered
        )
    );
    let (_, state, ..) = delivery(&central, &wake_id).await;
    assert_eq!(state, "failed");
    fixture.host.close().await;
}
