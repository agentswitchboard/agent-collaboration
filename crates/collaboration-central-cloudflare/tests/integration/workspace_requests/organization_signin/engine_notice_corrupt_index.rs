//! O2 on the workerd host, for damage to the Engine due index itself: a due entry
//! whose subject is not text, or whose due time no alarm can be published for,
//! never stops the alarm or another recipient's window; and a cancellation removes
//! only the windows it empties, never an unrelated empty window.
use super::engine_admin_support::*;
use super::engine_notice_isolation::{
    TwoRecipients, WINDOW, due_pair, notices, source_record, window_footprint, window_of,
};
use central_storage::SqlValue;
use workspace_model as m;

async fn notice_records(engine: &EngineOrg) -> i64 {
    engine
        .count(
            "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='notice_window'",
            vec![],
        )
        .await
}

/// Window items whose window row is gone; deferred foreign-key checks keep this 0.
async fn orphan_items(engine: &EngineOrg) -> i64 {
    engine
        .count(
            "SELECT COUNT(*) FROM mail_notification_window_items WHERE window_id NOT IN (SELECT window_id FROM mail_notification_windows)",
            vec![],
        )
        .await
}

/// B's next window, after a post, fires at its due time.
async fn fire_next_b(engine: &EngineOrg, pair: &TwoRecipients) {
    engine.post(&pair.thread).await;
    let (_, due_b) = window_of(engine, &pair.b).await.unwrap();
    engine.set(due_b);
    engine.after_event().await;
}

#[tokio::test]
async fn a_due_entry_whose_subject_is_not_text_never_holds_another_recipients_window() {
    // Arrange: A's due entry names its window as a blob, not as text.
    let engine = EngineOrg::new().await;
    let pair = due_pair(&engine).await;
    engine
        .raw(
            "UPDATE engine_due_entries SET subject_key=CAST(subject_key AS BLOB) WHERE work_kind='notice_window' AND subject_key=?",
            vec![text(&pair.window_a)],
        )
        .await;
    assert_eq!(
        engine
            .count(
                "SELECT COUNT(*) FROM engine_due_entries WHERE work_kind='notice_window' AND typeof(subject_key)='blob'",
                vec![],
            )
            .await,
        1
    );

    // Act
    engine.set(pair.due);
    engine.after_event().await;

    // Assert: B fires in the same pass; nothing names A's row, so nothing is charged.
    assert_eq!(
        notices(&engine, &pair.b).await,
        1,
        "B fires in the same pass"
    );
    assert!(
        window_of(&engine, &pair.b).await.is_none(),
        "B's window is spent"
    );
    assert_eq!(notices(&engine, &pair.a).await, 0);
    assert!(
        source_record(&engine).await.is_empty(),
        "the source is never charged"
    );
    assert_eq!(notice_records(&engine).await, 0);

    // Later passes are not held either.
    fire_next_b(&engine, &pair).await;
    assert_eq!(notices(&engine, &pair.b).await, 2);
    assert!(source_record(&engine).await.is_empty());
    engine.close().await;
}

#[tokio::test]
async fn an_unpublishable_due_time_never_stops_the_alarm_or_another_window() {
    // Arrange: A's due time is past the portable range; no alarm can be set for it.
    let engine = EngineOrg::new().await;
    let pair = due_pair(&engine).await;
    engine
        .raw(
            "UPDATE engine_due_entries SET effective_due_ms=-9007199254740992 WHERE work_kind='notice_window' AND subject_key=?",
            vec![text(&pair.window_a)],
        )
        .await;

    // Act: healthy writes commit; the first of them already runs A's damaged entry.
    let other = engine.thread().await;
    let c = engine.observer_session(&other, "o2-recipient-c").await;
    engine.post(&other).await;
    engine.settle_reply_drains().await;

    // Assert: A fails alone on its own record; its due time is then its next try, a
    // time an alarm can carry.
    let record = engine.record(WINDOW, &pair.window_a).await;
    assert_eq!(record[0][..2], [text("failing"), integer(1)]);
    let healed = engine
        .rows(
            "SELECT effective_due_ms FROM engine_due_entries WHERE work_kind='notice_window' AND subject_key=?",
            vec![text(&pair.window_a)],
        )
        .await;
    assert!(
        matches!(&healed[0][0], SqlValue::Integer(due) if due.get() > engine.now().timestamp_millis()),
        "A's next try replaces the damaged time: {healed:?}"
    );
    assert!(
        source_record(&engine).await.is_empty(),
        "the source is never charged"
    );

    // Act: the pass at both windows' due time runs.
    let (_, due_c) = window_of(&engine, &c).await.unwrap();
    let alarm = engine.alarm_ms().await.expect("the alarm is published");
    engine.set(pair.due);
    engine.after_event().await;

    // Assert: A's next try succeeds beside B, and A's record goes.
    assert!(
        alarm <= pair.due.timestamp_millis(),
        "A's next try wakes Central no later than its window: {alarm}"
    );
    assert_eq!(
        notices(&engine, &pair.a).await,
        1,
        "A fires once at its next try"
    );
    assert_eq!(
        notices(&engine, &pair.b).await,
        1,
        "B fires in the same pass"
    );
    assert!(
        engine.record(WINDOW, &pair.window_a).await.is_empty(),
        "A's success clears its record"
    );
    assert!(
        source_record(&engine).await.is_empty(),
        "the source is never charged"
    );
    assert!(
        engine.alarm_ms().await.is_some(),
        "the alarm is still published"
    );

    // C's window fires at its own time.
    engine.set(due_c.max(pair.due));
    engine.after_event().await;
    assert_eq!(notices(&engine, &c).await, 1);
    engine.close().await;
}

#[tokio::test]
async fn resolving_a_thread_leaves_an_unrelated_empty_window_that_lost_its_due_entry() {
    // Arrange: A's window is emptied and fails on its own record, then loses its
    // due entry too; C has a window for another thread.
    let engine = EngineOrg::new().await;
    let pair = due_pair(&engine).await;
    engine
        .raw(
            "DELETE FROM mail_notification_window_items WHERE window_id=?",
            vec![text(&pair.window_a)],
        )
        .await;
    engine.set(pair.due);
    engine.after_event().await;
    engine
        .raw(
            "DELETE FROM engine_due_entries WHERE work_kind='notice_window' AND subject_key=?",
            vec![text(&pair.window_a)],
        )
        .await;
    let record = engine.record(WINDOW, &pair.window_a).await;
    assert!(!record.is_empty(), "A keeps its failure record");
    assert_eq!(window_footprint(&engine, &pair.window_a).await, [1, 0, 0]);
    let other = engine.thread().await;
    let c = engine.observer_session(&other, "o2-recipient-c").await;
    engine.post(&other).await;
    assert!(window_of(&engine, &c).await.is_some());

    // Act: the other thread is resolved, cancelling every notice for it.
    let resolved = engine
        .request(
            Some(engine.workspace.clone()),
            m::WorkspaceOperation::ResolveThread {
                thread_id: other.clone(),
                closing_post: None,
            },
        )
        .await;
    assert!(
        matches!(resolved.result, m::WorkspaceResult::Done(_)),
        "{resolved:?}"
    );

    // Assert: only C's emptied window goes; A's window and record are untouched.
    assert!(
        window_of(&engine, &c).await.is_none(),
        "C's emptied window goes"
    );
    assert_eq!(
        engine
            .count(
                "SELECT COUNT(*) FROM mail_notification_window_items WHERE workspace_id=? AND thread_id=?",
                vec![text(&engine.workspace), text(&other)],
            )
            .await,
        0,
        "the resolved thread's items go with their windows"
    );
    assert_eq!(
        orphan_items(&engine).await,
        0,
        "no item names a missing window"
    );
    assert_eq!(window_footprint(&engine, &pair.window_a).await, [1, 0, 0]);
    assert_eq!(engine.record(WINDOW, &pair.window_a).await, record);
    engine.close().await;
}
