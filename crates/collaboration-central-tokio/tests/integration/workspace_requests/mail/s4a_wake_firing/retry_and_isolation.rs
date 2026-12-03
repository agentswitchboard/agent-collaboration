//! A retryable refusal retries once under a fresh offer and then retires, an earlier offer's
//! late outcome is fenced, a paused wake finishes at its end, and a damaged S4a wake row is
//! charged to its own attempt record without stopping any other wake.
use super::*;
use workspace_model::central_mail::{
    CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult, MessageRefusal,
    ReceiptResult,
};

fn cannot_steer() -> ReceiptKind {
    ReceiptKind::Refused {
        reason: MessageRefusal::CannotSteer,
    }
}

#[tokio::test]
async fn a_retryable_refusal_retries_once_under_a_new_offer_then_retires_with_the_first_fenced() {
    // Arrange: attempt 1 is refused because the session cannot be steered now.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let due = due_mark(fixture.clock.utc_now());
    let wake_id = send_once(&central, &target, 10, due).await;
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    let (delivery_id, _, _, first) = delivery(&central, &wake_id).await;
    assert_eq!(
        receipt(&fixture, &central, &first, cannot_steer()).await,
        MailReceiptSettlement::Applied
    );
    let retry_at = rows(
        &central,
        "SELECT state,next_retry_at FROM automation_wake_deliveries WHERE delivery_id=?",
        vec![text(&delivery_id)],
    )
    .await;

    // Act: the retry is due at the next five-minute mark; then both offers are answered.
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
    let refused_again = receipt(&fixture, &central, &second, cannot_steer()).await;
    fixture.set_utc(minutes(due, 10)).await;
    central.after_event().await.unwrap();

    // Assert: one retry under its own message, the first message's outcome changes nothing,
    // and a second retryable refusal retires the delivery with no third attempt.
    let retry_mark = minutes(due, 5).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    assert_eq!(retry_at, [vec![text("retryable"), text(retry_mark)]]);
    assert_eq!((retried.as_str(), attempt), ("dispatching", 2));
    assert_ne!(first, second);
    assert_eq!(
        late,
        MailReceiptSettlement::Stop(ReceiptResult::AlreadySettled)
    );
    assert_eq!(after_late, "dispatching");
    assert_eq!(refused_again, MailReceiptSettlement::Applied);
    let (_, retired, attempts, last) = delivery(&central, &wake_id).await;
    assert_eq!((retired.as_str(), attempts, last), ("retired", 2, second));
    let offers = rows(
        &central,
        "SELECT COUNT(*) FROM mail_messages WHERE message_kind='wake' AND json_extract(body,'$.wakeId')=?",
        vec![text(&wake_id)],
    )
    .await;
    assert_eq!(number(&offers[0][0]), 2, "never a third offer");
    fixture.host.close().await;
}

#[tokio::test]
async fn a_paused_s4a_wake_reaching_its_end_finishes_on_its_time_limit_and_leaves_the_due_table() {
    // Arrange: a repeating wake that ends at the third mark, paused at once.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let ends = minutes(due_mark(fixture.clock.utc_now()), 10);
    let created = command(
        &central,
        &target,
        json!({
            "kind": "send", "operationId": operation_id(20), "target": target,
            "timing": {"kind": "interval", "seconds": 300}, "expiry": {"kind": "at", "at": ends},
            "text": "check the build", "deliveryMode": "auto", "onExisting": "refuse",
        }),
    )
    .await;
    let WakeAnswer::Created { wake_id, .. } = created else {
        panic!("expected a created wake, got {created:?}");
    };
    let _ = command(
        &central,
        &target,
        json!({"kind": "pause", "operationId": operation_id(21), "wakeId": wake_id}),
    )
    .await;

    // Act
    fixture.set_utc(ends).await;
    central.after_event().await.unwrap();

    // Assert
    let ended = rows(
        &central,
        "SELECT state,finished_reason,(SELECT COUNT(*) FROM engine_due_entries WHERE work_kind='s4a_wake' AND subject_key=wake_id) FROM automation_wakes WHERE wake_id=?",
        vec![text(&wake_id)],
    )
    .await;
    assert_eq!(string(&ended[0][0]), "finished");
    assert_eq!(string(&ended[0][1]), "timeLimit");
    assert_eq!(number(&ended[0][2]), 0, "a finished wake has nothing due");
    fixture.host.close().await;
}

#[tokio::test]
async fn a_damaged_s4a_wake_charges_only_its_own_attempt_and_never_stops_other_wakes() {
    // Arrange: a healthy S4a wake, a damaged one and a legacy timer wake, all due together.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    let other = SessionRef {
        machine_id: target.machine_id.clone(),
        session_id: "other-session".parse().unwrap(),
    };
    register_live(&central, &target, 1).await;
    register_live(&central, &other, 2).await;
    let due = due_mark(fixture.clock.utc_now());
    let healthy = send_once(&central, &target, 30, due).await;
    let damaged = send_once(&central, &other, 31, due).await;
    raw(
        &central,
        "UPDATE automation_wakes SET timing_rule='{\"kind\":\"damaged\"}' WHERE wake_id=?",
        vec![text(&damaged)],
    )
    .await;
    let caller = fixture.fresh_caller(&fixture.caller).await;
    let legacy = fixture
        .host
        .request_central(
            &caller,
            CentralMailRequest {
                request_id: id(32),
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
    central.after_event().await.unwrap();

    // Assert: the healthy S4a wake and the legacy wake fired; the damaged wake fired nothing
    // and its failure is charged to its own `s4a_wake` attempt record alone.
    let (_, state, ..) = delivery(&central, &healthy).await;
    assert_eq!(state, "dispatching");
    let damaged_deliveries = rows(
        &central,
        "SELECT COUNT(*) FROM automation_wake_deliveries WHERE wake_id=?",
        vec![text(&damaged)],
    )
    .await;
    assert_eq!(number(&damaged_deliveries[0][0]), 0);
    let attempts = rows(
        &central,
        "SELECT subject_key,state FROM engine_work_attempts WHERE machine_kind IN ('s4a_wake','engine_source') ORDER BY subject_key",
        vec![],
    )
    .await;
    assert_eq!(attempts, [vec![text(&damaged), text("failing")]]);
    let legacy_done = rows(
        &central,
        "SELECT state FROM automation_wakes WHERE wake_id=?",
        vec![text(&legacy)],
    )
    .await;
    assert_eq!(legacy_done, [vec![text("done")]]);
    fixture.host.close().await;
}
