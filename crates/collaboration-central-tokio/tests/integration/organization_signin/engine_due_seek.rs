//! The Engine due index on the native host, for damage it must never spread: a due
//! list is one bounded index seek with no sort, so a damaged future item of one kind
//! is never read before its time and never holds a healthy item of that kind; an
//! item whose subject is not text is never read, so it fills no batch cap and asks
//! for no early pass; a live source's time no alarm can carry never stops the alarm,
//! and a source row left without its record asks for none; and the notice fallback
//! seeks above every publishable time, so it never reads a healthy future window.
// Test-only module: clippy's test allowances (clippy.toml) apply to its helpers.
#![cfg(test)]
use super::engine_admin_support::*;
use super::engine_notice_isolation::{WINDOW, due_pair, notices, source_record};
use super::support::text;
use central_storage::SqlValue;

/// The largest due time the alarm policy can publish, plus one.
const PAST_PUBLISHABLE: i64 = 9_223_372_036_855;

async fn wake_source_record(engine: &EngineOrg) -> Vec<Vec<SqlValue>> {
    engine.record("engine_source", "wake_timer").await
}

#[tokio::test]
async fn the_due_list_is_one_bounded_seek_on_the_due_index_with_no_sort() {
    // Arrange
    let engine = EngineOrg::new().await;

    // Act: the shipped statement's plan on the migrated schema.
    for kind in ["wake_timer", "workspace_drain"] {
        let plan = engine
            .rows(
                concat!(
                    "EXPLAIN QUERY PLAN ",
                    include_str!(
                        "../../../../fleet-engine/src/queries/read_projected_due_items.sql"
                    )
                ),
                vec![text(kind), integer(0), integer(251)],
            )
            .await;

        // Assert: both due-time bounds sit on engine_due_entries_seek, and nothing sorts.
        let details: Vec<String> = plan
            .iter()
            .filter_map(|row| match row.last() {
                Some(SqlValue::Text(detail)) => Some(detail.clone()),
                _ => None,
            })
            .collect();
        assert!(
            details.iter().any(|detail| {
                detail.starts_with("SEARCH engine_due_entries USING INDEX engine_due_entries_seek")
                    && detail.contains("work_kind=? AND entry_role=?")
                    && detail.contains("effective_due_ms<?")
            }),
            "{details:?}"
        );
        assert!(
            details.iter().all(|detail| !detail.contains("TEMP B-TREE")),
            "{details:?}"
        );
        eprintln!("{kind} plan {details:?}");
    }
    engine.close().await;
}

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
    engine.set(due).await;
    engine.after_event().await;

    // Assert: the healthy wake fires; nothing is charged to the wake source.
    assert_eq!(engine.wake_messages(&healthy).await, 1);
    assert_eq!(engine.wake_messages(&damaged).await, 0);
    assert!(
        wake_source_record(&engine).await.is_empty(),
        "the wake source is never charged"
    );
    assert!(engine.record("wake_timer", &healthy).await.is_empty());
    // Only notice windows wake Central for an item time no alarm can carry; the
    // damaged wake never asks for an immediate pass.
    let alarm = engine.alarm_ms().await;
    assert!(
        alarm.is_none_or(|alarm| alarm > (engine.now() + minutes(1)).timestamp_millis()),
        "{alarm:?}"
    );
    engine.close().await;
}

#[tokio::test]
async fn subjects_that_are_not_text_fill_no_batch_and_ask_for_no_early_pass() {
    // Arrange: more due notice items whose subject is a blob than one batch holds, a
    // wake that brings a pass on while they are due, and one healthy wake due later.
    let engine = EngineOrg::new().await;
    let pass_at = next_mark(engine.now()) + minutes(5);
    let first = engine.wake(pass_at, "first").await;
    let wake_due = pass_at + minutes(60);
    let wake = engine.wake(wake_due, "later").await;
    engine
        .raw(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 260)
             INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
             SELECT printf('019f0000-0000-7000-8000-%012x', i), 'notice_window', 'item',
                    CAST(printf('blob-subject-%d', i) AS BLOB), 0, 0, 0, ?, ?
             FROM n",
            vec![stamp(engine.now()), stamp(engine.now())],
        )
        .await;

    // Act: a pass runs with all of them due.
    engine.set(pass_at).await;
    engine.after_event().await;

    // Assert: the pass ran; no early pass is asked for, so the alarm is the healthy
    // wake's own time rather than thirty seconds on.
    assert_eq!(engine.wake_messages(&first).await, 1);
    assert_eq!(engine.alarm_ms().await, Some(wake_due.timestamp_millis()));
    assert!(source_record(&engine).await.is_empty());
    engine.set(wake_due).await;
    engine.after_event().await;
    assert_eq!(engine.wake_messages(&wake).await, 1);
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
        WINDOW,
        PAST_PUBLISHABLE,
    )
    .await;
    source_control_row(
        engine,
        "019f0000-0000-7000-8000-0000000000c2",
        "workspace_drain",
        -PAST_PUBLISHABLE,
    )
    .await;
}

/// The earliest due time of the healthy items left in the due table.
async fn earliest_item_due(engine: &EngineOrg) -> Option<i64> {
    match engine
        .rows(
            "SELECT MIN(effective_due_ms) FROM engine_due_entries WHERE entry_role = 'item'",
            vec![],
        )
        .await[0][0]
    {
        SqlValue::Integer(due) => Some(due.get()),
        SqlValue::Null => None,
        ref other => panic!("earliest item due: {other:?}"),
    }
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
    engine.set(due).await;
    engine.after_event().await;

    // Assert: the alarm is the wake's time, then the time of the work it left (its
    // message's expiry), never a pass pulled forward by the rows left behind.
    assert_eq!(before, Some(due.timestamp_millis()));
    assert_eq!(engine.wake_messages(&wake).await, 1);
    let remaining = earliest_item_due(&engine).await;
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
            "INSERT INTO engine_work_attempts VALUES ('019f0000-0000-7000-8000-0000000000d1','engine_source',?,'failing',1,?,'statement_rejected',NULL,?,?,NULL,?,?)",
            vec![
                text(WINDOW),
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
        WINDOW,
        PAST_PUBLISHABLE,
    )
    .await;

    // Act
    let wake = engine.wake(due, "healthy").await;
    let before = engine.alarm_ms().await;
    engine.set(due).await;
    engine.after_event().await;

    // Assert: the alarm is published at every step, and once the wake has fired it is
    // the source's own next try, never an unpublishable time and never now.
    assert_eq!(before, Some(due.timestamp_millis()));
    assert_eq!(engine.wake_messages(&wake).await, 1);
    assert_eq!(engine.alarm_ms().await, Some(next_try.timestamp_millis()));
    engine.close().await;
}

const UNPUBLISHABLE_NOTICES: &str =
    include_str!("../../../../fleet-engine/src/queries/read_unpublishable_subject_due_items.sql");

#[tokio::test]
async fn the_notice_fallback_seeks_above_every_publishable_time_with_no_sort() {
    // Arrange
    let engine = EngineOrg::new().await;
    let now = engine.now().timestamp_millis();

    // Act: the shipped statement's plan on the migrated schema.
    let plan = engine
        .rows(
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!(
                    "../../../../fleet-engine/src/queries/read_unpublishable_subject_due_items.sql"
                )
            ),
            vec![text(WINDOW), integer(now), integer(251)],
        )
        .await;

    // Assert: the lower bound sits on engine_due_entries_seek, and nothing sorts.
    let details: Vec<String> = plan
        .iter()
        .filter_map(|row| match row.last() {
            Some(SqlValue::Text(detail)) => Some(detail.clone()),
            _ => None,
        })
        .collect();
    assert!(
        details.iter().any(|detail| {
            detail.starts_with("SEARCH d USING INDEX engine_due_entries_seek")
                && detail.contains("work_kind=? AND entry_role=? AND effective_due_ms>?")
        }),
        "{details:?}"
    );
    assert!(
        details.iter().all(|detail| !detail.contains("TEMP B-TREE")),
        "{details:?}"
    );
    engine.close().await;
}

#[tokio::test]
async fn the_notice_fallback_reads_no_healthy_future_window() {
    // Arrange: a backlog of healthy future notice windows, and one past the range.
    let engine = EngineOrg::new().await;
    let now = engine.now().timestamp_millis();
    engine
        .raw(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
             INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
             SELECT printf('019f0000-0000-7000-8000-%012x', i), 'notice_window', 'item',
                    printf('healthy-%d', i), ? + i, ? + i, ? + i, ?, ?
             FROM n",
            vec![
                integer(now),
                integer(now),
                integer(now + 3_600_000),
                stamp(engine.now()),
                stamp(engine.now()),
            ],
        )
        .await;
    let read = |cap: i64| {
        engine.rows(
            UNPUBLISHABLE_NOTICES,
            vec![text(WINDOW), integer(now), integer(cap)],
        )
    };

    // Act and assert: on the healthy backlog alone nothing is read.
    assert!(read(251).await.is_empty());
    engine
        .raw(
            "INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
             VALUES ('019f0000-0000-7000-8000-00000000ffff','notice_window','item','damaged',?,?,?,?,?)",
            vec![
                integer(now),
                integer(now),
                integer(PAST_PUBLISHABLE),
                stamp(engine.now()),
                stamp(engine.now()),
            ],
        )
        .await;
    // Only the window past the range is read, however much room the cap leaves.
    let rows = read(251).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0][0], text("damaged"));
    engine.close().await;
}

#[tokio::test]
async fn a_notice_window_past_the_publishable_range_still_fails_alone_on_its_record() {
    // Arrange: A's window is due with B's, but A's stored time is past the range.
    let engine = EngineOrg::new().await;
    let pair = due_pair(&engine).await;
    engine
        .raw(
            "UPDATE engine_due_entries SET effective_due_ms=? WHERE work_kind='notice_window' AND subject_key=?",
            vec![integer(PAST_PUBLISHABLE), text(&pair.window_a)],
        )
        .await;

    // Act
    engine.set(pair.due).await;
    engine.after_event().await;

    // Assert: B fires; A fails on its own record; the source is never charged.
    assert_eq!(notices(&engine, &pair.b).await, 1);
    assert_eq!(notices(&engine, &pair.a).await, 0);
    let record = engine.record(WINDOW, &pair.window_a).await;
    assert_eq!(record[0][..2], [text("failing"), integer(1)]);
    assert!(source_record(&engine).await.is_empty());
    assert!(engine.alarm_ms().await.is_some());
    engine.close().await;
}
