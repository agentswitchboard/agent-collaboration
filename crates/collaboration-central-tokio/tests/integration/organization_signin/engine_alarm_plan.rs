//! The alarm statement's query plan on the native host: every read of the due index is a seek
//! with no sort, and however large the healthy backlog, only the readable seek (one row, by
//! `LIMIT 1`) ranges over publishable times; the attempt candidate starts from the attempts and
//! finds each window by its key, so it never walks the backlog.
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

    // Assert: the attempt candidate starts from the notice attempts and finds each window by
    // its key, and nothing else runs under it.
    let attempts = plan
        .iter()
        .find(|step| {
            step.detail.starts_with("SEARCH engine_work_attempts ")
                && step.detail.ends_with("(machine_kind=?)")
        })
        .unwrap_or_else(|| panic!("no attempt-driven read: {details:?}"));
    let under_attempt_candidate: Vec<&str> = plan
        .iter()
        .filter(|step| step.parent == attempts.parent)
        .map(|step| step.detail.as_str())
        .collect();
    assert_eq!(
        under_attempt_candidate,
        [
            attempts.detail.as_str(),
            "SEARCH d USING INDEX engine_due_entries_kind_role_subject (work_kind=? AND entry_role=? AND subject_key=?)",
        ],
        "{details:?}"
    );
    assert!(
        !ranged_under.contains(&subquery_of(attempts)),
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
