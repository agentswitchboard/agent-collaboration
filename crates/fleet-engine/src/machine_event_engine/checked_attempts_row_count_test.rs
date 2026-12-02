//! The attempt upsert must report exactly one changed row (guard map G91).
//!
//! The upsert always changes one row on SQLite, so the check only matters when the lent
//! transaction reports another count. This test lends a real Central transaction whose
//! driver reports one more changed row than the write made.
use sqlx::{
    Sqlite,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteQueryResult},
};

use super::*;

/// A lent Central transaction that reports one more changed row than each write made.
struct OverCountedTransaction(sqlx::Transaction<'static, Sqlite>);

impl CentralTransaction for OverCountedTransaction {
    type Database = Sqlite;

    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        &mut *self.0
    }

    fn rows_affected(result: SqliteQueryResult) -> u64 {
        result.rows_affected() + 1
    }
}

struct FixedAttemptId;

impl IdSource for FixedAttemptId {
    fn new_id(&self) -> uuid::Uuid {
        "019f0000-0000-7000-8000-000000000007".parse().unwrap()
    }
}

#[tokio::test]
async fn an_attempt_write_reporting_another_row_count_is_corrupt() {
    // Arrange
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().in_memory(true))
        .await
        .unwrap();
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&pool)
        .await
        .unwrap();
    let mut transaction = OverCountedTransaction(pool.begin().await.unwrap());
    let subject = EngineSubject {
        kind: central_engine_model::MachineKind("engine_fixture"),
        key: central_engine_model::InstanceKey("fixture".to_owned()),
    };
    let now = "2030-01-01T00:00:00Z".parse().unwrap();

    // Act
    let recorded = record_checked_attempt(
        &mut transaction,
        &subject,
        None,
        ItemFailureClass::StatementRejected,
        now,
        &FixedAttemptId,
    )
    .await
    .map(|record| record.is_some());

    // Assert
    assert!(
        matches!(
            &recorded,
            Err(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue { column },
            }) if column == "engine_work_attempts.failure_update"
        ),
        "an attempt write that reported another row count was accepted: {recorded:?}"
    );
}
