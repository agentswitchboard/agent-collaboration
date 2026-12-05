//! A delivery whose offer can no longer answer it on its own. At the offer's window end, the
//! delivery's own due row expires an offer Central's expiry never reached and settles the
//! delivery in the same commit, charging nothing. A delivery the Router holds whose hand-over
//! never came back is made uncertain by a reconcile, and the Router's later hand-over or
//! refusal is still recorded for the next reconcile to read. A due unit that waited on the
//! host's write lock acts on the time read inside its transaction.
use super::*;
use fleet_runtime::PausePoint;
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
    // Arrange: the offer's own expiry entry is gone, so Central's expiry never runs for it;
    // an earlier run of that expiry failed and left its attempt record.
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
    let failed_at = text(due.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    raw(
        &central,
        "INSERT INTO engine_work_attempts(attempt_id,machine_kind,subject_key,state,failure_count,next_try_at,last_failure,last_failure_detail,first_failed_at,last_failed_at,retired_at,created_at,updated_at) VALUES ('019f0000-0000-7000-8000-0000000e0080','system_message_expiry',?1,'failing',1,?2,'corrupt_row',NULL,?2,?2,NULL,?2,?2)",
        vec![text(&message), failed_at],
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
    // Engine health reads these rows by kind: the settled offer's expiry reports nothing.
    let expiry_health = rows(
        &central,
        "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='system_message_expiry' AND state IN ('failing','retired')",
        vec![],
    )
    .await;
    assert_eq!(number(&expiry_health[0][0]), 0);
    fixture.host.close().await;
}

#[tokio::test]
async fn a_retry_that_waits_on_the_write_lock_past_its_wakes_end_is_discarded_not_offered() {
    // Arrange: a repeating wake ending 6 minutes after it first fires. Attempt 1 is refused,
    // so its one retry is due at the next mark, before the end; the wake's own row backs off.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let _link = connect(&fixture).await;
    let due = due_mark(fixture.clock.utc_now());
    let wake_id =
        expiry_and_lifecycle::send_repeating(&central, &target, 90, minutes(due, 6)).await;
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    let (_, _, _, message) = delivery(&central, &wake_id).await;
    let refusal = retry_and_isolation::refused(MessageRefusal::CannotSteer);
    assert_eq!(
        receipt(&fixture, &central, &message, refusal).await,
        MailReceiptSettlement::Applied
    );
    raw(&central, "UPDATE engine_due_entries SET effective_due_ms=effective_due_ms+86400000 WHERE work_kind='s4a_wake' AND subject_key=?", vec![text(&wake_id)]).await;
    // Only this case's direct engine call drives the due rows.
    let _driver = central
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    fixture.set_utc(minutes(due, 5)).await;
    // Another committed write holds the host's write lock at the retry's due time.
    let storage = central.runtime().statement_host();
    let mut lock_holder = storage.hold_alarm_publication();
    let holder = tokio::spawn({
        let central = central.clone();
        let wake_id = wake_id.clone();
        async move {
            raw(
                &central,
                "UPDATE automation_wakes SET updated_at=updated_at WHERE wake_id=?",
                vec![text(&wake_id)],
            )
            .await;
        }
    });
    lock_holder.until_held().await;

    // Act: the retry is dispatched before the wake's end and queues on the lock; the injected
    // clock passes the end while it waits; then the lock is released.
    let drive = tokio::spawn({
        let central = central.clone();
        async move { central.after_event().await }
    });
    storage.until_batch_waiting().await;
    fixture.set_utc_while_a_batch_is_held(minutes(due, 7));
    lock_holder.release();
    holder.await.unwrap();
    drive.await.unwrap().unwrap();

    // Assert: inside its transaction the retry saw 10:07, past the end, so the wake finished
    // on its time limit and the retry was discarded; no second offer went out.
    let (_, state, ..) = delivery(&central, &wake_id).await;
    assert_eq!(state, "discarded");
    assert_eq!(offers(&central, &wake_id).await, 1);
    let ended = rows(
        &central,
        "SELECT state,finished_reason FROM automation_wakes WHERE wake_id=?",
        vec![text(&wake_id)],
    )
    .await;
    assert_eq!(ended, [vec![text("finished"), text("timeLimit")]]);
    fixture.host.close().await;
}

#[tokio::test]
async fn an_offer_body_that_is_not_json_fails_only_its_delivery_and_the_batch_goes_on() {
    // Arrange: two live targets whose one-shot wakes fire at the same mark, so both offers'
    // windows end together. Central's own expiry is gone for both, so each delivery's window
    // end runs the inline expiry. The offer of the delivery the batch visits first is damaged.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let _link = connect(&fixture).await;
    let first_target = session(&fixture.caller);
    let second_target = SessionRef {
        machine_id: first_target.machine_id.clone(),
        session_id: "second-target".to_owned().try_into().unwrap(),
    };
    register_live(&central, &first_target, 1).await;
    register_live(&central, &second_target, 2).await;
    let due = due_mark(fixture.clock.utc_now());
    let wakes = [
        send_once(&central, &first_target, 93, due).await,
        send_once(&central, &second_target, 94, due).await,
    ];
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    let mut fired = Vec::new();
    for wake_id in &wakes {
        let (delivery_id, _, _, message) = delivery(&central, wake_id).await;
        raw(
            &central,
            "DELETE FROM engine_due_entries WHERE work_kind='system_message_expiry' AND subject_key=?",
            vec![text(&message)],
        )
        .await;
        fired.push((wake_id.clone(), delivery_id, message));
    }
    // The due batch visits deliveries due together in subject order.
    fired.sort_by(|left, right| left.1.cmp(&right.1));
    let [
        (damaged_wake, damaged, damaged_offer),
        (healthy_wake, healthy, healthy_offer),
    ] = fired.as_slice()
    else {
        panic!("expected two deliveries, got {fired:?}");
    };
    raw(
        &central,
        "UPDATE mail_messages SET body='{not json' WHERE message_id=?",
        vec![text(damaged_offer)],
    )
    .await;

    // Act: one alarm at the shared window end.
    fixture.set_utc(due + chrono::Duration::hours(24)).await;
    central.after_event().await.unwrap();

    // Assert: the damaged delivery is charged to its own attempt record and left as it was;
    // the healthy one after it still expired its offer and settled in the same batch.
    let charged = rows(
        &central,
        "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='s4a_wake_delivery' AND subject_key=?",
        vec![text(damaged)],
    )
    .await;
    assert_eq!(number(&charged[0][0]), 1);
    assert_eq!(delivery(&central, damaged_wake).await.1, "dispatching");
    assert_eq!(
        mail_state(&central, damaged_offer).await,
        [vec![text("wake"), text("queued"), SqlValue::Null]]
    );
    assert_eq!(delivery(&central, healthy_wake).await.1, "uncertain");
    assert_eq!(
        mail_state(&central, healthy_offer).await,
        [vec![
            text("wake"),
            text("cancelled"),
            text("expired24Hours")
        ]]
    );
    assert!(delivery_due(&central, healthy).await.is_empty());
    fixture.host.close().await;
}

#[tokio::test]
async fn a_timer_wake_receipt_with_an_unreadable_body_applies_and_the_next_receipt_still_does() {
    // Arrange: a timer wake and an S4a wake fire at the same mark for one live, connected
    // target; the timer wake's message body is then damaged to text that is not JSON.
    use workspace_model::central_mail::{
        CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult,
    };
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let _link = connect(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let due = due_mark(fixture.clock.utc_now());
    let caller = fixture.fresh_caller(&fixture.caller).await;
    let timer = fixture
        .host
        .request_central(
            &caller,
            CentralMailRequest {
                request_id: id(9601),
                operation: CentralMailOperation::SetWake {
                    target: target.clone(),
                    due_at: due,
                    text: "timer wake".to_owned().try_into().unwrap(),
                },
            },
        )
        .await
        .unwrap();
    assert!(
        matches!(
            timer,
            CentralMailResult::Done(CentralMailAnswer::WakeSet { .. })
        ),
        "{timer:?}"
    );
    let wake_id = send_once(&central, &target, 96, due).await;
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    let (delivery_id, _, _, s4a_offer) = delivery(&central, &wake_id).await;
    let timer_rows = rows(
        &central,
        "SELECT message_id FROM mail_messages WHERE message_kind='wake' AND message_id<>?",
        vec![text(&s4a_offer)],
    )
    .await;
    let [timer_row] = timer_rows.as_slice() else {
        panic!("expected one timer wake message, got {timer_rows:?}");
    };
    let timer_offer: MessageId = string(&timer_row[0]).parse().unwrap();
    raw(
        &central,
        "UPDATE mail_messages SET body='{not json' WHERE message_id=?",
        vec![text(&timer_offer)],
    )
    .await;
    let custody = ReceiptKind::Delivered { arrived_at: due };

    // Act: the Router takes both into its inbox, the damaged timer wake first.
    let timer_custody = legacy_receipt(&fixture, &central, &timer_offer, custody.clone()).await;
    let s4a_custody = receipt(&fixture, &central, &s4a_offer, custody).await;

    // Assert: no S4a delivery claims the timer wake's message, so its body is never read and
    // its receipt applies; the S4a receipt after it is held as usual.
    assert_eq!(
        (timer_custody, s4a_custody),
        (
            MailReceiptSettlement::Applied,
            MailReceiptSettlement::Applied
        )
    );
    assert_eq!(
        mail_state(&central, &timer_offer).await,
        [vec![text("wake"), text("delivered"), SqlValue::Null]]
    );
    let (_, state, ..) = delivery(&central, &wake_id).await;
    assert_eq!(state, "dispatching");
    assert!(delivery_due(&central, &delivery_id).await.is_empty());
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
