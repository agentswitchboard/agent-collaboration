use super::{ApplyingRequestFailure, enrichment_failure_result};
use central_storage::{AlarmPublicationFailure, CorruptReason, StoreFailure};
use workspace_model::WorkspaceResult;

fn assert_contained(error: StoreFailure) {
    assert!(matches!(
        enrichment_failure_result(error.clone(), false),
        Ok(WorkspaceResult::CentralUnavailable)
    ));
    assert!(matches!(
        enrichment_failure_result(error, true),
        Ok(WorkspaceResult::OutcomeUnknown)
    ));
}

#[test]
fn enrichment_distinguishes_a_read_from_a_durable_answer() {
    assert_contained(StoreFailure::Unavailable);
    assert_contained(StoreFailure::AnswerLost);
    assert_contained(StoreFailure::Corrupt {
        reason: CorruptReason::BadValue {
            column: "missing actor identity".into(),
        },
    });
}

#[test]
fn enrichment_contains_every_corrupt_reason_regardless_of_column() {
    hegel::Hegel::new(|case: hegel::TestCase| {
        let column: String = case.draw(hegel::generators::text());
        for reason in [
            CorruptReason::MissingColumn {
                column: column.clone(),
            },
            CorruptReason::UnknownKind {
                column: column.clone(),
            },
            CorruptReason::BadValue { column },
        ] {
            assert_contained(StoreFailure::Corrupt { reason });
        }
    })
    .settings(hegel::Settings::new().test_cases(2000))
    .run();
}

#[test]
fn enrichment_preserves_the_alarm_publication_error() {
    for reason in [
        AlarmPublicationFailure::ClockUnavailable,
        AlarmPublicationFailure::EarliestDueOutOfRange,
        AlarmPublicationFailure::NowOutOfRange,
        AlarmPublicationFailure::NoLaterGridMark,
    ] {
        for durable_answer in [false, true] {
            let error = StoreFailure::AlarmUnpublishable { reason };
            assert!(matches!(
                enrichment_failure_result(error.clone(), durable_answer),
                Err(ApplyingRequestFailure::Store(observed)) if observed == error
            ));
        }
    }
}

use central_storage::{GuardedStatement, SqlValue};
use fleet_runtime::workspace_request_log::retain_workspace_request;
use sqlx::{Connection, Row, SqliteConnection};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const CUTOFF: &str = "2026-12-10T10:00:00Z";

fn retention_batch(serial: u32) -> Vec<GuardedStatement> {
    retain_workspace_request(
        &format!("019a0000-0000-7000-8001-{serial:012x}")
            .parse()
            .unwrap(),
        &"019a0000-0000-7000-8002-000000000001".parse().unwrap(),
        "digest",
        &WorkspaceResult::Refused(workspace_model::RefusalReason::RequestIdReused),
        "2026-12-11T10:00:00Z",
        CUTOFF,
    )
    .unwrap()
}

async fn request_log(expired: i64) -> SqliteConnection {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::workspace_migrator()
        .run(&mut db)
        .await
        .unwrap();
    sqlx::query(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<?1+5)
        INSERT INTO workspace_request_log
        SELECT printf('019a0000-0000-7000-8000-%012x',n),'caller','digest',printf('answer%d',n),
          strftime('%Y-%m-%dT%H:%M:%SZ',?2,printf('%d seconds',n-?1)),?2 FROM seq",
    )
    .bind(expired)
    .bind(CUTOFF)
    .execute(&mut db)
    .await
    .unwrap();
    db
}

async fn retain_batch(db: &mut SqliteConnection, serial: u32) {
    let mut tx = db.begin().await.unwrap();
    for guarded in retention_batch(serial) {
        let mut query = sqlx::query(guarded.statement.sql);
        for arg in guarded.statement.args {
            let SqlValue::Text(value) = arg else {
                panic!("unexpected retention bind")
            };
            query = query.bind(value);
        }
        query.execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn request_prune_seeks_the_age_index_and_deletes_by_rowid() {
    let mut db = request_log(200).await;
    let sql = retention_batch(1)[1].statement.sql;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
        .bind(CUTOFF)
        .fetch_all(&mut db)
        .await
        .unwrap();
    let plan = rows
        .iter()
        .map(|row| row.get::<&str, _>("detail"))
        .collect::<Vec<_>>()
        .join(" | ");
    eprintln!("prune plan {plan}");
    assert!(
        plan.contains(
            "SEARCH workspace_request_log USING COVERING INDEX request_log_age (created_at<?)"
        ),
        "{plan}"
    );
    assert!(
        plan.contains("SEARCH workspace_request_log USING INTEGER PRIMARY KEY (rowid=?)"),
        "{plan}"
    );
    assert!(
        !plan.contains("SCAN workspace_request_log") && !plan.contains("TEMP B-TREE FOR ORDER BY"),
        "{plan}"
    );
}

#[tokio::test]
async fn request_prune_drains_oldest_first_including_the_cutoff() {
    let mut db = request_log(200).await;
    for serial in 1..=4 {
        retain_batch(&mut db, serial).await;
        let answers: Vec<String> = sqlx::query_scalar(
            "SELECT answer FROM workspace_request_log WHERE caller='caller' ORDER BY created_at",
        )
        .fetch_all(&mut db)
        .await
        .unwrap();
        let removed = (serial * 64).min(200);
        assert_eq!(answers.len(), (205 - removed) as usize);
        assert_eq!(
            answers,
            (removed + 1..=205)
                .map(|n| format!("answer{n}"))
                .collect::<Vec<_>>()
        );
        let retained: u32 = sqlx::query_scalar("SELECT count(*) FROM workspace_request_log WHERE caller='019a0000-0000-7000-8002-000000000001' AND created_at>?")
            .bind(CUTOFF).fetch_one(&mut db).await.unwrap();
        assert_eq!(retained, serial);
    }
}

#[tokio::test]
async fn request_prune_cost_is_bounded_across_expired_backlogs() {
    let mut work = Vec::new();
    for size in [100, 5000] {
        let mut db = request_log(size).await;
        let steps = Arc::new(AtomicUsize::new(0));
        let meter = steps.clone();
        db.lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                meter.fetch_add(1, Ordering::Relaxed);
                true
            });
        retain_batch(&mut db, 1).await;
        db.lock_handle().await.unwrap().remove_progress_handler();
        work.push(steps.load(Ordering::Relaxed));
    }
    eprintln!("retention VM steps {work:?}");
    assert!(work[0] > 0 && work[1] < work[0] * 2, "{work:?}");
}
