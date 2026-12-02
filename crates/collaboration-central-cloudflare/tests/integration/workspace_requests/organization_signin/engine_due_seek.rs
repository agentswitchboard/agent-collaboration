//! The Engine due index on the workerd host, for damage it must never spread: a
//! damaged future item of one kind is never read before its time and never holds a
//! healthy item of that kind; a live source's time no alarm can carry never stops the
//! alarm; and a source row left without its record asks for none.
use super::engine_admin_support::*;
use central_storage::SqlValue;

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

/// A source-control row for `kind` whose projected time is `effective_ms`.
async fn source_control_row(engine: &EngineOrg, id: &str, kind: &str, effective_ms: i64) {
    engine
        .raw(
            "INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
             VALUES (?,?,'source_control',?,NULL,NULL,?,?,?)",
            vec![
                text(id),
                text(kind),
                text(kind),
                integer(effective_ms),
                stamp(engine.now()),
                stamp(engine.now()),
            ],
        )
        .await;
}

/// Leaves the notice source's and the drain source's control rows behind with no
/// attempt record, each holding a time past the publishable range.
async fn leave_source_rows_without_records(engine: &EngineOrg) {
    source_control_row(
        engine,
        "019f0000-0000-7000-8000-0000000000c1",
        "notice_window",
        PAST_PUBLISHABLE,
    )
    .await;
    source_control_row(
        engine,
        "019f0000-0000-7000-8000-0000000000c2",
        "legacy_workspace_drains",
        -PAST_PUBLISHABLE,
    )
    .await;
}

#[tokio::test]
async fn an_idle_organization_with_source_rows_left_without_their_records_asks_for_no_alarm() {
    // Arrange: nothing to do but the rows left behind.
    let engine = EngineOrg::new().await;
    leave_source_rows_without_records(&engine).await;

    // Act: a pass runs and publishes the next alarm.
    engine.after_event().await;

    // Assert: there is nothing to wake for, so no alarm, not a pass every 30 seconds.
    assert_eq!(engine.alarm_ms().await, None);
    engine.close().await;
}

#[tokio::test]
async fn source_rows_left_without_their_records_never_move_the_alarm_off_the_work() {
    // Arrange
    let engine = EngineOrg::new().await;
    leave_source_rows_without_records(&engine).await;
    let due = next_mark(engine.now()) + minutes(5);

    // Act: a healthy write publishes the alarm, and its wake fires.
    let wake = engine.wake(due, "healthy").await;
    let before = engine.alarm_ms().await;
    engine.set(due);
    engine.after_event().await;

    // Assert: the alarm is the wake's time, then the time of the work it left (its
    // message's expiry), never a pass pulled forward by the rows left behind.
    assert_eq!(before, Some(due.timestamp_millis()));
    assert_eq!(engine.wake_messages(&wake).await, 1);
    let remaining = match engine
        .rows(
            "SELECT MIN(effective_due_ms) FROM engine_due_entries WHERE entry_role = 'item'",
            vec![],
        )
        .await[0][0]
    {
        SqlValue::Integer(due) => Some(due.get()),
        SqlValue::Null => None,
        ref other => panic!("earliest item due: {other:?}"),
    };
    assert!(
        remaining.is_some_and(|remaining| remaining > (due + minutes(1)).timestamp_millis()),
        "{remaining:?}"
    );
    assert_eq!(engine.alarm_ms().await, remaining);
    engine.close().await;
}

#[tokio::test]
async fn a_live_source_time_no_alarm_can_carry_falls_back_to_its_next_try() {
    // Arrange: the notice source is failing, next tried ten minutes after the wake, but
    // its control row holds a time past the publishable range.
    let engine = EngineOrg::new().await;
    let due = next_mark(engine.now()) + minutes(5);
    let next_try = due + minutes(10);
    engine
        .raw(
            "INSERT INTO engine_work_attempts VALUES ('019f0000-0000-7000-8000-0000000000d1','engine_source','notice_window','failing',1,?,'statement_rejected',NULL,?,?,NULL,?,?)",
            vec![
                stamp(next_try),
                stamp(engine.now()),
                stamp(engine.now()),
                stamp(engine.now()),
                stamp(engine.now()),
            ],
        )
        .await;
    source_control_row(
        &engine,
        "019f0000-0000-7000-8000-0000000000c3",
        "notice_window",
        PAST_PUBLISHABLE,
    )
    .await;

    // Act
    let wake = engine.wake(due, "healthy").await;
    let before = engine.alarm_ms().await;
    engine.set(due);
    engine.after_event().await;

    // Assert: the alarm is published at every step, and once the wake has fired it is
    // the source's own next try, never an unpublishable time and never now.
    assert_eq!(before, Some(due.timestamp_millis()));
    assert_eq!(engine.wake_messages(&wake).await, 1);
    assert_eq!(engine.alarm_ms().await, Some(next_try.timestamp_millis()));
    engine.close().await;
}
