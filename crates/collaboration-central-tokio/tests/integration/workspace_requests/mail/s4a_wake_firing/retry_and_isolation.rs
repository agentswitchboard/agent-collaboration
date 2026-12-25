//! The Router holds a wake and then refuses it for its session: a retryable refusal retries
//! once under a fresh offer and then retires, an earlier offer's late outcome is fenced, a
//! session no Router owns fails the delivery, and a timer wake keeps its settled answer. A
//! damaged S4a wake or delivery is charged to its own attempt record without stopping others.
use super::*;
use workspace_model::central_mail::{
    CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult, MessageRefusal,
    ReceiptResult,
};

pub(super) fn refused(reason: MessageRefusal) -> ReceiptKind {
    ReceiptKind::Refused { reason }
}

/// The Router takes the offer into its inbox, then refuses it for the session.
pub(super) async fn hold_then_refuse(
    fixture: &Fixture,
    central: &Runtime,
    message: &MessageId,
    reason: MessageRefusal,
) -> (MailReceiptSettlement, MailReceiptSettlement) {
    let at = fixture.clock.utc_now();
    let custody = receipt(
        fixture,
        central,
        message,
        ReceiptKind::Delivered { arrived_at: at },
    )
    .await;
    let refusal = receipt(fixture, central, message, refused(reason)).await;
    (custody, refusal)
}

#[tokio::test]
async fn cannot_queue_ends_one_occurrence_without_a_retry_and_allows_the_next() {
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let _link = connect(&fixture).await;
    let ends = minutes(fixture.clock.utc_now(), 60);
    let WakeAnswer::Created {
        wake_id,
        next_due_at: due,
        ..
    } = command(
        &central,
        &target,
        json!({
            "kind": "send", "operationId": operation_id(71), "target": target,
            "timing": {"kind": "interval", "seconds": 600}, "expiry": {"kind": "at", "at": ends},
            "text": "check the build", "deliveryMode": "queue", "onExisting": "refuse",
        }),
    )
    .await
    else {
        panic!("expected a created wake")
    };
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    let (id, _, _, message) = delivery(&central, &wake_id).await;

    let answered =
        hold_then_refuse(&fixture, &central, &message, MessageRefusal::CannotQueue).await;
    assert_eq!(
        answered,
        (
            MailReceiptSettlement::Applied,
            MailReceiptSettlement::Applied
        )
    );
    assert_eq!(
        delivery_state(&central, &wake_id).await,
        json!({"state":"failed", "reason":"noQueue"})
    );
    assert_eq!(
        mail_state(&central, &message).await,
        [vec![text("wake"), text("failed"), text("cannotQueue")]]
    );
    assert!(delivery_due(&central, &id).await.is_empty());

    fixture.set_utc(minutes(due, 5)).await;
    central.after_event().await.unwrap();
    assert_eq!(offers(&central, &wake_id).await, 1);
    fixture.set_utc(minutes(due, 10)).await;
    central.after_event().await.unwrap();
    assert_eq!(offers(&central, &wake_id).await, 2);
    let deliveries = rows(&central,
        "SELECT state,attempt_count FROM automation_wake_deliveries WHERE wake_id=? ORDER BY covered_through_at",
        vec![text(&wake_id)]).await;
    assert_eq!(
        deliveries,
        [
            vec![text("failed"), SqlValue::Integer(0_i64.try_into().unwrap())],
            vec![
                text("dispatching"),
                SqlValue::Integer(1_i64.try_into().unwrap())
            ],
        ]
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn a_held_wake_refused_as_unsteerable_retries_once_under_a_new_offer_then_retires() {
    // Arrange: attempt 1 is held by the Router, then refused: the session cannot be steered.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let _link = connect(&fixture).await;
    let due = due_mark(fixture.clock.utc_now());
    let wake_id = send_once(&central, &target, 10, due).await;
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    let (delivery_id, _, _, first) = delivery(&central, &wake_id).await;
    let answered = hold_then_refuse(&fixture, &central, &first, MessageRefusal::CannotSteer).await;
    let retry_at = rows(
        &central,
        "SELECT state,next_retry_at FROM automation_wake_deliveries WHERE delivery_id=?",
        vec![text(&delivery_id)],
    )
    .await;

    // Act: the retry is due at the next five-minute mark; it is held and refused again.
    fixture.set_utc(minutes(due, 5)).await;
    central.after_event().await.unwrap();
    let (_, retried, attempt, second) = delivery(&central, &wake_id).await;
    let late = receipt(
        &fixture,
        &central,
        &first,
        ReceiptKind::Seen {
            completed_at: minutes(due, 6),
        },
    )
    .await;
    let (_, after_late, ..) = delivery(&central, &wake_id).await;
    let answered_again =
        hold_then_refuse(&fixture, &central, &second, MessageRefusal::CannotSteer).await;
    fixture.set_utc(minutes(due, 10)).await;
    central.after_event().await.unwrap();

    // Assert: each refusal of a held wake settled its attempt; one retry under its own
    // message; the first message's late outcome changes nothing; no third attempt.
    let applied = (
        MailReceiptSettlement::Applied,
        MailReceiptSettlement::Applied,
    );
    assert_eq!((answered, answered_again), (applied, applied));
    let retry_mark = minutes(due, 5).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    assert_eq!(retry_at, [vec![text("retryable"), text(retry_mark)]]);
    assert_eq!((retried.as_str(), attempt), ("dispatching", 2));
    assert_ne!(first, second);
    assert_eq!(
        late,
        MailReceiptSettlement::Stop(ReceiptResult::AlreadySettled)
    );
    assert_eq!(after_late, "dispatching");
    let (_, retired, attempts, last) = delivery(&central, &wake_id).await;
    assert_eq!(
        (retired.as_str(), attempts, last),
        ("retired", 2, second.clone())
    );
    assert_eq!(
        mail_state(&central, &second).await,
        [vec![text("wake"), text("failed"), text("cannotSteer")]]
    );
    assert_eq!(offers(&central, &wake_id).await, 2, "never a third offer");
    fixture.host.close().await;
}

#[tokio::test]
async fn a_held_wake_whose_session_is_unknown_fails_while_a_held_timer_wake_stays_settled() {
    // Arrange: an S4a wake and a legacy timer wake for the same session, both held.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let _link = connect(&fixture).await;
    let due = due_mark(fixture.clock.utc_now());
    let wake_id = send_once(&central, &target, 11, due).await;
    let caller = fixture.fresh_caller(&fixture.caller).await;
    let legacy = fixture
        .host
        .request_central(
            &caller,
            CentralMailRequest {
                request_id: id(12),
                operation: CentralMailOperation::SetWake {
                    target: target.clone(),
                    due_at: due,
                    text: "legacy".to_owned().try_into().unwrap(),
                },
            },
        )
        .await
        .unwrap();
    let CentralMailResult::Done(CentralMailAnswer::WakeSet {
        wake_id: legacy, ..
    }) = legacy
    else {
        panic!("legacy wake refused: {legacy:?}");
    };
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    let (_, _, _, message) = delivery(&central, &wake_id).await;
    let timer_offer = rows(
        &central,
        "SELECT message_id FROM mail_messages WHERE message_kind='wake' AND json_extract(body,'$.wakeId')=?",
        vec![text(&legacy)],
    )
    .await;
    let timer_offer: MessageId = string(&timer_offer[0][0]).parse().unwrap();

    // Act
    let s4a = hold_then_refuse(&fixture, &central, &message, MessageRefusal::UnknownSession).await;
    let timer = (
        legacy_receipt(
            &fixture,
            &central,
            &timer_offer,
            ReceiptKind::Delivered {
                arrived_at: fixture.clock.utc_now(),
            },
        )
        .await,
        legacy_receipt(
            &fixture,
            &central,
            &timer_offer,
            refused(MessageRefusal::UnknownSession),
        )
        .await,
    );

    // Assert: the S4a hand-off failed for good; the timer wake's held message is untouched.
    assert_eq!(
        s4a,
        (
            MailReceiptSettlement::Applied,
            MailReceiptSettlement::Applied
        )
    );
    assert_eq!(
        delivery_state(&central, &wake_id).await,
        json!({"state": "failed", "reason": "sessionGone"})
    );
    assert_eq!(
        timer,
        (
            MailReceiptSettlement::Applied,
            MailReceiptSettlement::Stop(ReceiptResult::AlreadySettled)
        )
    );
    assert_eq!(
        mail_state(&central, &timer_offer).await,
        [vec![text("wake"), text("delivered"), SqlValue::Null]]
    );
    fixture.host.close().await;
}

/// Sessions `number` on the fixture machine, each registered live.
async fn sessions(central: &Runtime, target: &SessionRef, names: &[&str]) -> Vec<SessionRef> {
    let mut found = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let session = SessionRef {
            machine_id: target.machine_id.clone(),
            session_id: (*name).parse().unwrap(),
        };
        register_live(central, &session, u32::try_from(index).unwrap() + 2).await;
        found.push(session);
    }
    found
}

/// The S4a attempt records and any source record, by subject.
async fn attempt_records(central: &Runtime) -> Vec<Vec<SqlValue>> {
    rows(
        central,
        "SELECT machine_kind,subject_key FROM engine_work_attempts WHERE machine_kind IN ('s4a_wake','s4a_wake_delivery','engine_source') ORDER BY machine_kind,subject_key",
        vec![],
    )
    .await
}

#[tokio::test]
async fn damaged_s4a_wakes_and_due_rows_charge_only_their_own_subjects() {
    // Arrange: a healthy wake, a wake with damaged timing, a wake whose due row's time cannot
    // be read, a wake with a value of the wrong stored type, and a legacy timer wake.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let _link = connect(&fixture).await;
    let others = sessions(&central, &target, &["damaged", "unreadable", "mistyped"]).await;
    let due = due_mark(fixture.clock.utc_now());
    let healthy = send_once(&central, &target, 30, due).await;
    let damaged = send_once(&central, &others[0], 31, due).await;
    let unreadable = send_once(&central, &others[1], 32, due).await;
    let mistyped = send_once(&central, &others[2], 33, due).await;
    raw(
        &central,
        "UPDATE automation_wakes SET timing_rule='{\"kind\":\"damaged\"}' WHERE wake_id=?",
        vec![text(&damaged)],
    )
    .await;
    raw(&central, "UPDATE engine_due_entries SET occurrence_ms=9223372036855 WHERE work_kind='s4a_wake' AND subject_key=?", vec![text(&unreadable)]).await;
    raw(
        &central,
        "UPDATE automation_wakes SET text=CAST('wake' AS BLOB) WHERE wake_id=?",
        vec![text(&mistyped)],
    )
    .await;
    let caller = fixture.fresh_caller(&fixture.caller).await;
    let legacy = fixture
        .host
        .request_central(
            &caller,
            CentralMailRequest {
                request_id: id(34),
                operation: CentralMailOperation::SetWake {
                    target: target.clone(),
                    due_at: due,
                    text: "legacy".to_owned().try_into().unwrap(),
                },
            },
        )
        .await
        .unwrap();
    let CentralMailResult::Done(CentralMailAnswer::WakeSet {
        wake_id: legacy, ..
    }) = legacy
    else {
        panic!("legacy wake refused: {legacy:?}");
    };

    // Act
    fixture.set_utc(due).await;
    let fired = central.after_event().await.unwrap();

    // Assert: the healthy S4a wake and the legacy wake fired; each damaged wake fired nothing
    // and is charged to its own `s4a_wake` record; the source carries nothing.
    let (_, state, ..) = delivery(&central, &healthy).await;
    assert_eq!(state, "dispatching");
    assert_eq!(fired.work.wakes_fired, 2);
    for wake in [&damaged, &unreadable, &mistyped] {
        assert_eq!(offers(&central, wake).await, 0);
    }
    let mut expected = vec![
        vec![text("s4a_wake"), text(&damaged)],
        vec![text("s4a_wake"), text(&unreadable)],
        vec![text("s4a_wake"), text(&mistyped)],
    ];
    expected.sort_by_key(|row| string(&row[1]));
    assert_eq!(attempt_records(&central).await, expected);
    let legacy_done = rows(
        &central,
        "SELECT state FROM automation_wakes WHERE wake_id=?",
        vec![text(&legacy)],
    )
    .await;
    assert_eq!(legacy_done, [vec![text("done")]]);
    fixture.host.close().await;
}

#[tokio::test]
async fn a_damaged_s4a_delivery_charges_only_its_own_record_while_its_neighbour_retries() {
    // Arrange: two wakes whose attempt 1 was refused, both retrying at the next mark; one
    // delivery row is damaged.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let _link = connect(&fixture).await;
    let others = sessions(&central, &target, &["neighbour"]).await;
    let due = due_mark(fixture.clock.utc_now());
    let healthy = send_once(&central, &target, 40, due).await;
    let broken = send_once(&central, &others[0], 41, due).await;
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    for wake in [&healthy, &broken] {
        let (_, _, _, message) = delivery(&central, wake).await;
        let refusal = refused(MessageRefusal::CannotSteer);
        assert_eq!(
            receipt(&fixture, &central, &message, refusal).await,
            MailReceiptSettlement::Applied
        );
    }
    let (broken_delivery, ..) = delivery(&central, &broken).await;
    raw(&central, "UPDATE automation_wake_deliveries SET state_json='{\"state\":\"invented\"}' WHERE delivery_id=?", vec![text(&broken_delivery)]).await;

    // Act
    fixture.set_utc(minutes(due, 5)).await;
    central.after_event().await.unwrap();

    // Assert
    let (_, retried, attempt, _) = delivery(&central, &healthy).await;
    assert_eq!((retried.as_str(), attempt), ("dispatching", 2));
    assert_eq!(offers(&central, &broken).await, 1);
    assert_eq!(
        attempt_records(&central).await,
        [vec![text("s4a_wake_delivery"), text(&broken_delivery)]]
    );
    fixture.host.close().await;
}
