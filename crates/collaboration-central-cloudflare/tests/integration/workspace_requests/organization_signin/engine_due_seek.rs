//! The Engine due index on the workerd host, for damage it must never spread: a
//! damaged future item of one kind is never read before its time and never holds a
//! healthy item of that kind, and a source time no alarm can carry never stops the
//! alarm.
use super::engine_admin_support::*;

/// The largest due time the alarm policy can publish, plus one.
const PAST_PUBLISHABLE: i64 = 9_223_372_036_855;

#[tokio::test]
async fn a_damaged_future_wake_never_holds_a_due_wake_or_charges_the_wake_source() {
    // Arrange: one wake due now and another whose stored time is past what an alarm
    // can carry.
    let engine = EngineOrg::new().await;
    let due = next_mark(engine.now()) + minutes(5);
    let healthy = engine.wake(due, "healthy").await;
    let damaged = engine.wake(due + minutes(5), "damaged").await;
    engine
        .raw(
            "UPDATE engine_due_entries SET effective_due_ms=? WHERE work_kind='wake_timer' AND subject_key=?",
            vec![integer(PAST_PUBLISHABLE), text(&damaged)],
        )
        .await;

    // Act
    engine.set(due);
    engine.after_event().await;

    // Assert: the healthy wake fires; nothing is charged to the wake source.
    assert_eq!(engine.wake_messages(&healthy).await, 1);
    assert_eq!(engine.wake_messages(&damaged).await, 0);
    assert!(
        engine
            .record("engine_source", "wake_timer")
            .await
            .is_empty(),
        "the wake source is never charged"
    );
    let alarm = engine.alarm_ms().await;
    assert!(
        alarm.is_none_or(|alarm| alarm > (engine.now() + minutes(1)).timestamp_millis()),
        "the damaged wake never asks for an immediate pass: {alarm:?}"
    );
    engine.close().await;
}

#[tokio::test]
async fn a_source_time_no_alarm_can_carry_never_stops_the_alarm() {
    // Arrange: the notice source's control row holds a time past the publishable range.
    let engine = EngineOrg::new().await;
    engine
        .raw(
            "INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
             VALUES ('019f0000-0000-7000-8000-0000000000c1','notice_window','source_control','notice_window',NULL,NULL,?,?,?)",
            vec![integer(-PAST_PUBLISHABLE), stamp(engine.now()), stamp(engine.now())],
        )
        .await;
    let due = next_mark(engine.now()) + minutes(5);

    // Act: a healthy write commits and publishes the alarm.
    let wake = engine.wake(due, "healthy").await;

    // Assert: the alarm is published, no later than the wake, and the wake fires.
    let alarm = engine.alarm_ms().await.expect("the alarm is published");
    assert!(alarm <= due.timestamp_millis(), "{alarm}");
    engine.set(due);
    engine.after_event().await;
    assert_eq!(engine.wake_messages(&wake).await, 1);
    assert!(
        engine.alarm_ms().await.is_some(),
        "the alarm stays published"
    );
    engine.close().await;
}
