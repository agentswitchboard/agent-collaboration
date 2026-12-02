//! The Engine alarm on the native host for every time a due row can hold: a live
//! source whose control row holds no time still wakes Central at its next try, or now
//! when that cannot be read, while a retired one never wakes an idle organization; a
//! notice window stored below the publishable range, or at a fractional time inside
//! it, wakes Central on its own and then fails alone on its own record; and every read
//! of the due index in the alarm statement is a seek with no sort.
// Test-only module: clippy's test allowances (clippy.toml) apply to its helpers.
#![cfg(test)]
use super::engine_admin_support::*;
use super::engine_notice_isolation::{WINDOW, source_record};
use super::support::text;
use central_storage::SqlValue;

/// The smallest due time the alarm policy can publish, minus one.
const BELOW_PUBLISHABLE: i64 = -9_223_372_036_855;
const DRAINS: &str = "legacy_workspace_drains";

/// Records a failing attempt for `kind` and `subject`, next tried at `next_try_at`.
async fn failing_record(
    engine: &EngineOrg,
    id: &str,
    kind: &str,
    subject: &str,
    next_try_at: SqlValue,
) {
    engine
        .raw(
            "INSERT INTO engine_work_attempts VALUES (?,?,?,'failing',1,?,'statement_rejected',NULL,?,?,NULL,?,?)",
            vec![
                text(id),
                text(kind),
                text(subject),
                next_try_at,
                stamp(engine.now()),
                stamp(engine.now()),
                stamp(engine.now()),
                stamp(engine.now()),
            ],
        )
        .await;
}

/// A source-control row for `kind` that holds no projected time at all.
async fn timeless_source_control_row(engine: &EngineOrg, id: &str, kind: &str) {
    engine
        .raw(
            "INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
             VALUES (?,?,'source_control',?,NULL,NULL,NULL,?,?)",
            vec![
                text(id),
                text(kind),
                text(kind),
                stamp(engine.now()),
                stamp(engine.now()),
            ],
        )
        .await;
}

/// Asserts the published alarm asks for the next pass: work due now is published a
/// short spacing ahead, well inside a minute.
async fn assert_immediate_pass(engine: &EngineOrg) {
    let alarm = engine.alarm_ms().await;
    assert!(
        alarm.is_some_and(|alarm| alarm <= (engine.now() + minutes(1)).timestamp_millis()),
        "{alarm:?}"
    );
}

#[tokio::test]
async fn a_live_source_whose_control_row_holds_no_time_still_wakes_at_its_next_try() {
    // Arrange: the drain source fails, next tried in twenty minutes, and its control
    // row holds no time.
    let engine = EngineOrg::new().await;
    let drain_try = next_mark(engine.now()) + minutes(20);
    failing_record(
        &engine,
        "019f0000-0000-7000-8000-0000000000d2",
        DRAINS,
        "all",
        stamp(drain_try),
    )
    .await;
    timeless_source_control_row(&engine, "019f0000-0000-7000-8000-0000000000c2", DRAINS).await;

    // Act
    engine.after_event().await;

    // Assert: Central wakes for the drain source's next try, never not at all.
    assert_eq!(engine.alarm_ms().await, Some(drain_try.timestamp_millis()));

    // Arrange: the notice source fails too, next tried sooner, its row holding no time.
    let notice_try = drain_try - minutes(10);
    failing_record(
        &engine,
        "019f0000-0000-7000-8000-0000000000d1",
        "engine_source",
        WINDOW,
        stamp(notice_try),
    )
    .await;
    timeless_source_control_row(&engine, "019f0000-0000-7000-8000-0000000000c1", WINDOW).await;

    // Act
    engine.after_event().await;

    // Assert: the notice source's next try is now the earliest wake.
    assert_eq!(engine.alarm_ms().await, Some(notice_try.timestamp_millis()));
    engine.close().await;
}

#[tokio::test]
async fn a_live_source_with_no_time_and_an_unreadable_next_try_wakes_central_now() {
    // Arrange: the notice source fails with a next try no clock can read, its control
    // row holds no time, and a healthy wake is due an hour on.
    let engine = EngineOrg::new().await;
    failing_record(
        &engine,
        "019f0000-0000-7000-8000-0000000000d1",
        "engine_source",
        WINDOW,
        text("not-a-time"),
    )
    .await;
    timeless_source_control_row(&engine, "019f0000-0000-7000-8000-0000000000c1", WINDOW).await;

    // Act: the wake's write publishes the alarm.
    engine
        .wake(next_mark(engine.now()) + minutes(60), "later")
        .await;

    // Assert: the source is retried in the next pass rather than held until the wake.
    assert_immediate_pass(&engine).await;
    engine.close().await;
}

#[tokio::test]
async fn a_retired_source_never_wakes_an_idle_organization() {
    // Arrange: the notice source's record is retired; its control row stays behind.
    let engine = EngineOrg::new().await;
    engine
        .raw(
            "INSERT INTO engine_work_attempts VALUES ('019f0000-0000-7000-8000-0000000000d1','engine_source',?,'retired',4,NULL,'statement_rejected',NULL,?,?,?,?,?)",
            vec![
                text(WINDOW),
                stamp(engine.now()),
                stamp(engine.now()),
                stamp(engine.now()),
                stamp(engine.now()),
                stamp(engine.now()),
            ],
        )
        .await;
    timeless_source_control_row(&engine, "019f0000-0000-7000-8000-0000000000c1", WINDOW).await;

    // Act
    engine.after_event().await;

    // Assert: a retired source holds its kind without waking Central.
    assert_eq!(engine.alarm_ms().await, None);
    engine.close().await;
}

/// Stores a notice window item due at the bound time.
const NOTICE_AT: &str = "INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
     VALUES ('019f0000-0000-7000-8000-0000000000e1','notice_window','item',?,0,0,?,?,?)";
/// Stores a notice window item due half a millisecond after the bound time: the
/// column keeps a fractional real as it is.
const NOTICE_HALF_AFTER: &str = "INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
     VALUES ('019f0000-0000-7000-8000-0000000000e1','notice_window','item',?,0,0,? + 0.5,?,?)";

/// A notice window item named `subject`, stored by `statement` around `bound`.
async fn damaged_notice(engine: &EngineOrg, subject: &str, statement: &'static str, bound: i64) {
    engine
        .raw(
            statement,
            vec![
                text(subject),
                integer(bound),
                stamp(engine.now()),
                stamp(engine.now()),
            ],
        )
        .await;
}

/// The stored due time of `subject`'s notice window item.
async fn stored_due(engine: &EngineOrg, subject: &str) -> SqlValue {
    engine
        .rows(
            "SELECT effective_due_ms FROM engine_due_entries WHERE work_kind='notice_window' AND subject_key=?",
            vec![text(subject)],
        )
        .await[0][0]
        .clone()
}

/// Asserts `subject` failed alone on its own record, its stored time healed to its
/// next try, and the alarm is published for that try.
async fn failed_alone(engine: &EngineOrg, subject: &str, after: i64) {
    let record = engine.record(WINDOW, subject).await;
    assert_eq!(record[0][..2], [text("failing"), integer(1)], "{record:?}");
    assert!(
        source_record(engine).await.is_empty(),
        "the source is never charged"
    );
    let SqlValue::Integer(healed) = stored_due(engine, subject).await else {
        panic!("the next try replaces the damaged time");
    };
    assert!(healed.get() > after, "{healed:?}");
    assert_eq!(engine.alarm_ms().await, Some(healed.get()));
}

#[tokio::test]
async fn a_notice_window_below_the_publishable_range_wakes_central_and_fails_alone() {
    // Arrange: one notice window stored below every time an alarm can carry, and a
    // healthy wake due an hour on.
    let engine = EngineOrg::new().await;
    damaged_notice(&engine, "below-range", NOTICE_AT, BELOW_PUBLISHABLE).await;

    // Act: the wake's write publishes the alarm.
    let wake = engine
        .wake(next_mark(engine.now()) + minutes(60), "later")
        .await;

    // Assert: the damaged window asks for the next pass, not the wake's time.
    assert_immediate_pass(&engine).await;

    // Act: the pass it asked for runs.
    let alarm = engine.alarm_ms().await.unwrap();
    engine
        .set(chrono::DateTime::from_timestamp_millis(alarm).unwrap())
        .await;
    engine.after_event().await;

    // Assert: it fails alone on its record; the wake is untouched.
    failed_alone(&engine, "below-range", alarm).await;
    assert_eq!(engine.wake_messages(&wake).await, 0);
    engine.close().await;
}

#[tokio::test]
async fn a_notice_window_at_a_fractional_time_wakes_central_at_the_next_millisecond() {
    // Arrange: on an otherwise idle organization, one notice window stored a minute
    // and half a millisecond on.
    let engine = EngineOrg::new().await;
    let whole = engine.now().timestamp_millis() + 60_000;
    damaged_notice(&engine, "fractional", NOTICE_HALF_AFTER, whole).await;
    assert_eq!(
        engine
            .rows(
                "SELECT typeof(effective_due_ms) FROM engine_due_entries WHERE subject_key='fractional'",
                vec![],
            )
            .await[0][0],
        text("real")
    );

    // Act: a pass runs before it is due and publishes the alarm.
    engine.after_event().await;

    // Assert: Central wakes at the first whole millisecond the due read takes it.
    assert_eq!(engine.alarm_ms().await, Some(whole + 1));

    // Act: that pass runs.
    let at = chrono::DateTime::from_timestamp_millis(whole + 1).unwrap();
    engine.set(at).await;
    engine.after_event().await;

    // Assert: it fails alone on its record, and its next try is published.
    failed_alone(&engine, "fractional", whole + 1).await;
    engine.close().await;
}

/// Stores a second, healthy notice window item due at the bound time.
const HEALTHY_NOTICE_AT: &str = "INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
     VALUES ('019f0000-0000-7000-8000-0000000000e2','notice_window','item',?,0,0,?,?,?)";

/// Records that `subject`'s notice window is retired: it is never tried again.
async fn retired_window(engine: &EngineOrg, subject: &str) {
    engine
        .raw(
            "INSERT INTO engine_work_attempts VALUES ('019f0000-0000-7000-8000-0000000000d4','notice_window',?,'retired',4,NULL,'statement_rejected',NULL,?,?,?,?,?)",
            vec![
                text(subject),
                stamp(engine.now()),
                stamp(engine.now()),
                stamp(engine.now()),
                stamp(engine.now()),
                stamp(engine.now()),
            ],
        )
        .await;
}

/// A time two minutes on, past the look-ahead of a pass run now: no pass takes it.
fn beyond_look_ahead(engine: &EngineOrg) -> i64 {
    engine.now().timestamp_millis() + 120_000
}

/// A fractional notice window two minutes on, whose attempt waits for its next try ten
/// minutes after that; returns the window's whole millisecond and the next try.
async fn fractional_window_in_backoff(engine: &EngineOrg) -> (i64, Time) {
    let base = beyond_look_ahead(engine);
    let next_try = chrono::DateTime::from_timestamp_millis(base + 600_000).unwrap();
    damaged_notice(engine, "fractional", NOTICE_HALF_AFTER, base).await;
    failing_record(
        engine,
        "019f0000-0000-7000-8000-0000000000d3",
        WINDOW,
        "fractional",
        stamp(next_try),
    )
    .await;
    (base, next_try)
}

#[tokio::test]
async fn a_fractional_notice_window_waiting_for_its_next_try_wakes_central_at_that_try() {
    // Arrange: on an otherwise idle organization.
    let engine = EngineOrg::new().await;
    let (_, next_try) = fractional_window_in_backoff(&engine).await;

    // Act
    engine.after_event().await;

    // Assert: the attempt's next try, never its stored time's next millisecond.
    assert_eq!(engine.alarm_ms().await, Some(next_try.timestamp_millis()));
    engine.close().await;
}

#[tokio::test]
async fn a_fractional_notice_window_in_backoff_never_hides_a_later_healthy_window() {
    // Arrange: the waiting fractional window sorts first; a healthy one is due between it
    // and its next try.
    let engine = EngineOrg::new().await;
    let (base, _) = fractional_window_in_backoff(&engine).await;
    let healthy = base + 100_000;
    damaged_notice(&engine, "healthy", HEALTHY_NOTICE_AT, healthy).await;

    // Act
    engine.after_event().await;

    // Assert: Central wakes for the healthy window, before the waiting one's next try.
    assert_eq!(engine.alarm_ms().await, Some(healthy));
    engine.close().await;
}

#[tokio::test]
async fn a_retired_fractional_notice_window_never_wakes_an_idle_organization() {
    // Arrange
    let engine = EngineOrg::new().await;
    damaged_notice(
        &engine,
        "fractional",
        NOTICE_HALF_AFTER,
        beyond_look_ahead(&engine),
    )
    .await;
    retired_window(&engine, "fractional").await;

    // Act
    engine.after_event().await;

    // Assert: a retired window never wakes Central, however its time is stored.
    assert_eq!(engine.alarm_ms().await, None);
    engine.close().await;
}

#[tokio::test]
async fn every_due_index_read_in_the_alarm_statement_is_a_seek_with_no_sort() {
    // Arrange
    let engine = EngineOrg::new().await;

    // Act: the shipped statement's plan on the migrated schema.
    let plan = engine
        .rows(
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!("../../../../fleet-engine/src/queries/read_indexed_alarm_inputs.sql")
            ),
            vec![text(r#"["notice_window","wake_timer"]"#)],
        )
        .await;

    // Assert: the readable, below-range and above-range item reads each seek on
    // engine_due_entries_seek; nothing scans the due table, and nothing sorts.
    let details: Vec<String> = plan
        .iter()
        .filter_map(|row| match row.last() {
            Some(SqlValue::Text(detail)) => Some(detail.clone()),
            _ => None,
        })
        .collect();
    let seeks = |bound: &str| {
        details.iter().any(|detail| {
            detail.starts_with("SEARCH d USING ")
                && detail.ends_with(&format!(
                    "INDEX engine_due_entries_seek (work_kind=? AND entry_role=? AND {bound})"
                ))
        })
    };
    assert!(
        seeks("effective_due_ms>? AND effective_due_ms<?"),
        "{details:?}"
    );
    assert!(seeks("effective_due_ms<?"), "{details:?}");
    assert!(seeks("effective_due_ms>?"), "{details:?}");
    assert!(
        details
            .iter()
            .all(|detail| !detail.starts_with("SCAN d") && !detail.contains("TEMP B-TREE")),
        "{details:?}"
    );
    engine.close().await;
}
