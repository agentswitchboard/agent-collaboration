//! The alarm statement's query plan on the native host: every read of the due index is a seek
//! with no sort, and however large the healthy backlog, only the readable seek (one row, by
//! `LIMIT 1`) ranges over publishable times. Only fractional entries need a retry lookup.
// Test-only module: clippy's test allowances (clippy.toml) apply to its helpers.
#![cfg(test)]
use super::engine_admin_support::*;
use super::support::text;
use central_storage::SqlValue;
use std::collections::{BTreeMap, BTreeSet};

/// One line of `EXPLAIN QUERY PLAN`: its id, its parent's id and what it does.
struct PlanStep {
    id: i64,
    parent: i64,
    detail: String,
}

fn integer_column(value: &SqlValue) -> i64 {
    match value {
        SqlValue::Integer(value) => value.get(),
        other => panic!("plan column: {other:?}"),
    }
}

/// The shipped alarm statement's plan on the migrated schema, for the notice and wake kinds.
async fn alarm_plan(engine: &EngineOrg) -> Vec<PlanStep> {
    engine
        .rows(
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!("../../../../fleet-engine/src/queries/read_indexed_alarm_inputs.sql")
            ),
            vec![text(r#"["notice_window","wake_timer"]"#)],
        )
        .await
        .iter()
        .map(|row| match row.as_slice() {
            [id, parent, _, SqlValue::Text(detail)] => PlanStep {
                id: integer_column(id),
                parent: integer_column(parent),
                detail: detail.clone(),
            },
            other => panic!("plan row: {other:?}"),
        })
        .collect()
}

/// A seek on engine_due_entries_seek bounded by `bound`.
fn due_seek(detail: &str, bound: &str) -> bool {
    detail.starts_with("SEARCH d USING ")
        && detail.ends_with(&format!(
            "INDEX engine_due_entries_seek (work_kind=? AND entry_role=? AND {bound})"
        ))
}

const PUBLISHABLE_RANGE: &str = "effective_due_ms>? AND effective_due_ms<?";

#[tokio::test]
async fn every_due_index_read_in_the_alarm_statement_is_a_seek_with_no_sort() {
    // Arrange
    let engine = EngineOrg::new().await;

    // Act
    let plan = alarm_plan(&engine).await;

    // Assert: the readable, below-range and above-range item reads each seek on
    // engine_due_entries_seek; nothing scans the due table, and nothing sorts.
    let details: Vec<&str> = plan.iter().map(|step| step.detail.as_str()).collect();
    for bound in [
        PUBLISHABLE_RANGE,
        "effective_due_ms<?",
        "effective_due_ms>?",
    ] {
        assert!(
            details.iter().any(|detail| due_seek(detail, bound)),
            "{bound}: {details:?}"
        );
    }
    assert!(
        details
            .iter()
            .all(|detail| !detail.starts_with("SCAN d") && !detail.contains("TEMP B-TREE")),
        "{details:?}"
    );
    engine.close().await;
}

async fn indexed_alarm_steps(failures: i64) -> u64 {
    use collaboration_central_conformance::open_notice_fixtures as notices;
    use sqlx::{Connection, SqliteConnection};
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&mut db)
        .await
        .unwrap();
    for sql in [
        "INSERT INTO signin_organization_identity VALUES ('019f0000-0000-7000-8500-000000000001','fixture',1,1)",
        notices::OPEN_WINDOW,
        notices::OPEN_ITEM,
        notices::DUE_ENTRY,
        notices::WAITING,
        notices::FRACTIONAL,
    ] {
        assert_eq!(
            sqlx::query(sql)
                .execute(&mut db)
                .await
                .unwrap()
                .rows_affected(),
            1
        );
    }
    let seeded = sqlx::query(notices::UNRELATED_FAILURES)
        .bind(failures)
        .execute(&mut db)
        .await
        .unwrap();
    assert_eq!(seeded.rows_affected(), u64::try_from(failures).unwrap());
    let tags = serde_json::to_string(&fleet_engine::DueKind::GRID.map(fleet_engine::DueKind::tag))
        .unwrap();
    let steps = Arc::new(AtomicU64::new(0));
    let counted = Arc::clone(&steps);
    db.lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counted.fetch_add(1, Ordering::Relaxed);
            true
        });
    let values = sqlx::query_scalar::<_, Option<i64>>(include_str!(
        "../../../../fleet-engine/src/queries/read_indexed_alarm_inputs.sql"
    ))
    .bind(tags)
    .fetch_all(&mut db)
    .await
    .unwrap();
    db.lock_handle().await.unwrap().remove_progress_handler();
    assert_eq!(values, [Some(1_200_000)]);
    steps.load(Ordering::Relaxed)
}

#[tokio::test]
async fn indexed_alarm_work_stays_bounded_as_unrelated_attempts_grow() {
    let small = indexed_alarm_steps(100).await;
    let large = indexed_alarm_steps(5000).await;
    eprintln!("indexed alarm VM steps 100={small} 5000={large}");
    assert!(small > 0 && large > 0 && large < 2 * small);
}

#[tokio::test]
async fn a_healthy_backlog_is_ranged_over_only_by_the_one_row_readable_seek() {
    // Arrange: two thousand healthy future notice windows and no attempt records.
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

    // Act
    let plan = alarm_plan(&engine).await;

    // Assert: the publishable range is walked under one subquery alone, the readable seek.
    let details: Vec<&str> = plan.iter().map(|step| step.detail.as_str()).collect();
    let by_id: BTreeMap<i64, &PlanStep> = plan.iter().map(|step| (step.id, step)).collect();
    let subquery_of = |step: &PlanStep| {
        by_id
            .get(&step.parent)
            .map_or("", |parent| parent.detail.as_str())
            .to_owned()
    };
    let ranged_under: BTreeSet<String> = plan
        .iter()
        .filter(|step| due_seek(&step.detail, PUBLISHABLE_RANGE))
        .map(subquery_of)
        .collect();
    assert_eq!(ranged_under.len(), 1, "{ranged_under:?}: {details:?}");

    // The fourth candidate must probe attempts by both kind and subject.
    let fractional = plan
        .iter()
        .find(|step| {
            step.detail == "SEARCH d USING INDEX engine_due_entries_fractional (work_kind=?)"
        })
        .unwrap_or_else(|| panic!("missing fractional seek: {details:?}"));
    let under_attempt_candidate: Vec<&str> = plan
        .iter()
        .filter(|step| step.parent == fractional.parent)
        .map(|step| step.detail.as_str())
        .collect();
    assert_eq!(
        under_attempt_candidate,
        [
            fractional.detail.as_str(),
            "SEARCH engine_work_attempts USING INDEX central_work_attempts_subject (machine_kind=? AND subject_key=?)",
        ],
        "{details:?}"
    );
    assert!(
        !ranged_under.contains(&subquery_of(fractional)),
        "{details:?}"
    );
    assert!(
        details
            .iter()
            .all(|detail| !detail.starts_with("SCAN d") && !detail.contains("TEMP B-TREE")),
        "{details:?}"
    );
    engine.close().await;
}

#[tokio::test]
async fn closing_discovery_seeks_only_new_deadlines_even_beside_an_overdue_backlog() {
    let engine = EngineOrg::new().await;
    let start = engine.now().timestamp_millis();
    let bindings = |end| {
        vec![
            text(r#"["notice_window","wake_timer"]"#),
            integer(start),
            integer(end),
        ]
    };
    let plan = engine
        .rows(
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!("../../../../fleet-engine/src/queries/read_newly_due.sql")
            ),
            bindings(start + 200),
        )
        .await;
    let details: Vec<_> = plan
        .iter()
        .map(|row| match &row[3] {
            SqlValue::Text(detail) => detail.as_str(),
            other => panic!("plan detail {other:?}"),
        })
        .collect();
    assert!(
        details
            .iter()
            .any(|detail| due_seek(detail, PUBLISHABLE_RANGE)),
        "{details:?}"
    );
    assert!(
        details.iter().all(|detail| !detail.starts_with("SCAN d ")
            && !detail.contains("TEMP B-TREE")
            && !detail.starts_with("SCAN engine_work_attempts")),
        "{details:?}"
    );

    engine.raw("WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i<2000)
        INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,effective_due_ms,created_at,updated_at)
        SELECT printf('019f0000-0000-7000-8000-%012x',i),'notice_window','item',printf('window-%d',i),
        CASE WHEN i=2000 THEN ?+200 ELSE ?-i END,?,? FROM n",
        vec![integer(start),integer(start),stamp(engine.now()),stamp(engine.now())]).await;
    const NEWLY_DUE: &str = include_str!("../../../../fleet-engine/src/queries/read_newly_due.sql");
    assert!(
        engine
            .rows(NEWLY_DUE, bindings(start + 199))
            .await
            .is_empty()
    );
    assert_eq!(
        engine.rows(NEWLY_DUE, bindings(start + 200)).await,
        [vec![integer(1)]]
    );
    engine.close().await;
}

const RUNNABLE_LOOK_AHEAD: &str =
    include_str!("../../../../fleet-engine/src/queries/read_runnable_look_ahead.sql");

#[tokio::test]
async fn the_look_ahead_reads_one_bounded_page_and_skips_timers_that_wait_for_their_retry() {
    // Arrange: 5,000 wakes that failed once and wait for a retry inside the look-ahead.
    let engine = EngineOrg::new().await;
    let now = engine.now();
    let start = now.timestamp_millis();
    let retry = now + chrono::Duration::seconds(20);
    let bindings = |kinds: &str| {
        vec![
            text(kinds),
            integer(start),
            integer(start + 50_000),
            integer(100),
        ]
    };
    let wakes = r#"["wake_timer","automation_timer"]"#;
    engine.raw("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<5000)
        INSERT INTO engine_work_attempts(attempt_id,machine_kind,subject_key,state,failure_count,next_try_at,last_failure,first_failed_at,last_failed_at,created_at,updated_at)
        SELECT printf('019f0000-0000-7000-8000-%012x',i),'wake_timer',printf('wake-%d',i),'failing',1,?1,'corrupt_row',?2,?2,?2,?2 FROM n",
        vec![stamp(retry),stamp(now)]).await;
    engine.raw("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<5000)
        INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,effective_due_ms,created_at,updated_at)
        SELECT printf('019f0000-0000-7000-9000-%012x',i),'wake_timer','item',printf('wake-%d',i),?1,?2,?2 FROM n",
        vec![integer(retry.timestamp_millis()),stamp(now)]).await;

    // Act and assert: the plan seeks the due index and each attempt, and sorts nothing.
    let details: Vec<_> = engine
        .rows(
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!("../../../../fleet-engine/src/queries/read_runnable_look_ahead.sql")
            ),
            bindings(wakes),
        )
        .await
        .iter()
        .map(|row| match &row[3] {
            SqlValue::Text(detail) => detail.clone(),
            other => panic!("plan detail {other:?}"),
        })
        .collect();
    assert!(
        details
            .iter()
            .any(|detail| detail.contains("engine_due_entries_seek")
                && detail.contains("effective_due_ms<?")),
        "{details:?}"
    );
    assert!(
        details.iter().all(|detail| !detail.starts_with("SCAN d")
            && !detail.starts_with("SCAN engine_work_attempts")
            && !detail.contains("TEMP B-TREE")),
        "{details:?}"
    );

    // A waiting retry is no work, a timer of another kind in the same window is.
    assert!(
        engine
            .rows(RUNNABLE_LOOK_AHEAD, bindings(wakes))
            .await
            .is_empty()
    );
    engine.raw("INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,effective_due_ms,created_at,updated_at)
        VALUES('019f0000-0000-7000-a000-000000000001','automation_timer','item','healthy',?1,?2,?2)",
        vec![integer(start+50_000),stamp(now)]).await;
    assert_eq!(
        engine.rows(RUNNABLE_LOOK_AHEAD, bindings(wakes)).await,
        [vec![integer(1)]]
    );
    // A source that waits for its own retry holds all of its timers.
    engine.raw("INSERT INTO engine_work_attempts(attempt_id,machine_kind,subject_key,state,failure_count,next_try_at,last_failure,first_failed_at,last_failed_at,created_at,updated_at)
        VALUES('019f0000-0000-7000-b000-000000000001','engine_source','automation_timer','failing',1,?1,'corrupt_row',?2,?2,?2,?2)",
        vec![stamp(retry),stamp(now)]).await;
    assert!(
        engine
            .rows(RUNNABLE_LOOK_AHEAD, bindings(wakes))
            .await
            .is_empty()
    );
    engine.close().await;
}
