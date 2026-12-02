//! What recording a checked attempt writes (guard map G91).
//!
//! A failure the attempt policy leaves unchanged writes nothing, and an attempt recorded for a
//! subject that projects a due item refreshes that item's effective due time. Both run on a
//! real Central schema through a plainly counted lent transaction.
use std::num::NonZeroU32;

use sqlx::{
    Sqlite,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteQueryResult},
};

use super::*;
use crate::{DueItemKey, DueKind, DueOwnerTiming, DueTableChange};

struct CountedTransaction(sqlx::Transaction<'static, Sqlite>);

impl CentralTransaction for CountedTransaction {
    type Database = Sqlite;

    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        &mut *self.0
    }

    fn rows_affected(result: SqliteQueryResult) -> u64 {
        result.rows_affected()
    }
}

struct FixedAttemptId;

impl IdSource for FixedAttemptId {
    fn new_id(&self) -> uuid::Uuid {
        "019f0000-0000-7000-8000-000000000008".parse().unwrap()
    }
}

async fn central_transaction() -> CountedTransaction {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().in_memory(true))
        .await
        .unwrap();
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&pool)
        .await
        .unwrap();
    CountedTransaction(pool.begin().await.unwrap())
}

#[tokio::test]
async fn a_failure_the_policy_leaves_unchanged_records_nothing() {
    // Arrange: the subject's attempt is already retired.
    let mut transaction = central_transaction().await;
    let subject = EngineSubject {
        kind: central_engine_model::MachineKind("engine_fixture"),
        key: central_engine_model::InstanceKey("retired".to_owned()),
    };
    let now: EngineTime = "2030-01-01T00:00:00Z".parse().unwrap();
    let retired = FailureRecord {
        attempt_id: "019f0000-0000-7000-8000-000000000009".parse().unwrap(),
        failure_count: NonZeroU32::new(2).unwrap(),
        state: AttemptState::Retired { retired_at: now },
        last_failure: ItemFailureClass::StatementRejected,
        first_failed_at: now,
        last_failed_at: now,
        created_at: now,
        updated_at: now,
    };

    // Act
    let recorded = record_checked_attempt(
        &mut transaction,
        &subject,
        Some(&retired),
        ItemFailureClass::StatementRejected,
        now,
        &FixedAttemptId,
    )
    .await
    .map(|record| record.is_some());

    // Assert
    assert_eq!(
        recorded,
        Ok(false),
        "a failure the attempt policy left unchanged was recorded"
    );
}

#[tokio::test]
async fn recording_an_attempt_refreshes_the_due_item_it_projects() {
    // Arrange: an approval due item, published a day ahead.
    let mut transaction = central_transaction().await;
    let now: EngineTime = "2030-01-01T00:00:00Z".parse().unwrap();
    let base: EngineTime = "2030-01-02T00:00:00Z".parse().unwrap();
    let key = DueItemKey {
        kind: DueKind::ApprovalRequestExpiry,
        subject: central_engine_model::InstanceKey("guard-witness-refresh".to_owned()),
    };
    crate::apply_due_table_change(
        &mut transaction,
        &DueTableChange::PublishItem(DueOwnerTiming::at(key.clone(), base).unwrap()),
        now,
    )
    .await
    .unwrap();
    let subject = EngineSubject {
        kind: central_engine_model::MachineKind(key.kind.tag()),
        key: key.subject.clone(),
    };
    let effective = "SELECT effective_due_ms FROM engine_due_entries WHERE subject_key = 'guard-witness-refresh'";
    let before: Option<i64> = sqlx::query_scalar(effective)
        .fetch_one(&mut *transaction.0)
        .await
        .unwrap();

    // Act
    let recorded = record_checked_attempt(
        &mut transaction,
        &subject,
        None,
        ItemFailureClass::StatementRejected,
        now,
        &FixedAttemptId,
    )
    .await;
    let after: Option<i64> = sqlx::query_scalar(effective)
        .fetch_one(&mut *transaction.0)
        .await
        .unwrap();

    // Assert
    assert!(recorded.is_ok_and(|record| record.is_some()));
    assert_ne!(
        after, before,
        "an attempt recorded for a due item left its due time unrefreshed"
    );
}
