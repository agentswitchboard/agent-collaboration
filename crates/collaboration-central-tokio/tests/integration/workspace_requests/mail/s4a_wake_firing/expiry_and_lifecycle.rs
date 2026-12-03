//! An offer that expired while the step after its expiry never ran still leaves its delivery
//! uncertain through the delivery's own due row; a retry that runs after its wake's end
//! finishes the wake instead of handing off again; a later tick collapsed into the open
//! delivery is covered on the delivery row and counts as no fire.
use super::*;
use workspace_model::central_mail::MessageRefusal;

/// A repeating wake every five minutes from the next mark but one, ending at `ends`.
pub(super) async fn send_repeating(
    central: &Runtime,
    target: &SessionRef,
    number: u32,
    ends: Timestamp,
) -> WakeId {
    let answer = command(
        central,
        target,
        json!({
            "kind": "send", "operationId": operation_id(number), "target": target,
            "timing": {"kind": "interval", "seconds": 300}, "expiry": {"kind": "at", "at": ends},
            "text": "check the build", "deliveryMode": "queue", "onExisting": "refuse",
        }),
    )
    .await;
    let WakeAnswer::Created { wake_id, .. } = answer else {
        panic!("expected a created wake, got {answer:?}");
    };
    wake_id
}

#[tokio::test]
async fn an_offer_expired_without_its_follow_up_step_still_leaves_the_delivery_uncertain() {
    // Arrange: a fired wake whose offer Central expires; the step after the expiry never runs
    // (the expiry's own commit is written here exactly as the mail owner writes it).
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let _link = connect(&fixture).await;
    let due = due_mark(fixture.clock.utc_now());
    let wake_id = send_once(&central, &target, 60, due).await;
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    let (delivery_id, _, _, message) = delivery(&central, &wake_id).await;
    raw(&central, "UPDATE mail_messages SET state='cancelled', failure_reason='expired24Hours' WHERE message_id=?", vec![text(&message)]).await;
    raw(
        &central,
        "DELETE FROM engine_due_entries WHERE work_kind='system_message_expiry' AND subject_key=?",
        vec![text(&message)],
    )
    .await;
    let gap = delivery(&central, &wake_id).await.1;

    // Act: the next alarm at the offer's window end.
    fixture.set_utc(due + chrono::Duration::hours(24)).await;
    central.after_event().await.unwrap();

    // Assert: the delivery's own due row made it uncertain, with nothing left due.
    assert_eq!(gap, "dispatching");
    let (_, state, ..) = delivery(&central, &wake_id).await;
    assert_eq!(state, "uncertain");
    assert!(delivery_due(&central, &delivery_id).await.is_empty());
    fixture.host.close().await;
}

#[tokio::test]
async fn a_retry_that_runs_after_its_wake_ended_finishes_the_wake_and_hands_off_nothing() {
    // Arrange: a repeating wake ending 15 minutes after it first fires; attempt 1 is refused,
    // so its retry is due at the next mark. The wake's own row is backing off.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let _link = connect(&fixture).await;
    let due = due_mark(fixture.clock.utc_now());
    let wake_id = send_repeating(&central, &target, 61, minutes(due, 15)).await;
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    let (delivery_id, _, _, message) = delivery(&central, &wake_id).await;
    let refusal = retry_and_isolation::refused(MessageRefusal::CannotSteer);
    assert_eq!(
        receipt(&fixture, &central, &message, refusal).await,
        MailReceiptSettlement::Applied
    );
    raw(&central, "UPDATE engine_due_entries SET effective_due_ms=effective_due_ms+86400000 WHERE work_kind='s4a_wake' AND subject_key=?", vec![text(&wake_id)]).await;

    // Act: the retry runs late, after the wake's end.
    fixture.set_utc(minutes(due, 15)).await;
    central.after_event().await.unwrap();

    // Assert
    let (_, state, ..) = delivery(&central, &wake_id).await;
    assert_eq!(state, "discarded");
    let ended = rows(
        &central,
        "SELECT state,finished_reason FROM automation_wakes WHERE wake_id=?",
        vec![text(&wake_id)],
    )
    .await;
    assert_eq!(ended, [vec![text("finished"), text("timeLimit")]]);
    assert_eq!(offers(&central, &wake_id).await, 1);
    assert!(delivery_due(&central, &delivery_id).await.is_empty());
    fixture.host.close().await;
}

#[tokio::test]
async fn a_tick_collapsed_into_the_open_delivery_is_covered_on_the_delivery_and_fires_nothing() {
    // Arrange: a repeating wake whose first delivery is still in flight at the next tick.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let _link = connect(&fixture).await;
    let due = due_mark(fixture.clock.utc_now());
    let wake_id = send_repeating(&central, &target, 62, minutes(due, 30)).await;
    fixture.set_utc(due).await;
    let first = central.after_event().await.unwrap();

    // Act
    fixture.set_utc(minutes(due, 5)).await;
    let second = central.after_event().await.unwrap();

    // Assert: one fire, one offer, and the delivery covers what the wake says it covers.
    assert_eq!((first.work.wakes_fired, second.work.wakes_fired), (1, 0));
    assert_eq!(offers(&central, &wake_id).await, 1);
    let covered = rows(
        &central,
        "SELECT d.covered_through_at, json_extract(w.delivery_link_json,'$.coveredThroughAt') FROM automation_wake_deliveries d JOIN automation_wakes w ON w.wake_id=d.wake_id WHERE d.wake_id=?",
        vec![text(&wake_id)],
    )
    .await;
    let mark = minutes(due, 5);
    assert_eq!(string(&covered[0][0]).parse::<Timestamp>().unwrap(), mark);
    assert_eq!(string(&covered[0][1]).parse::<Timestamp>().unwrap(), mark);
    fixture.host.close().await;
}
