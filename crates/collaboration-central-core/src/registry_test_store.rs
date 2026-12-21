use crate::kek_ledger::StatementStore;
use central_storage::{
    BatchOutcome, ReadOutcome, SafeInteger, SqlValue, Statement, StatementBatch, StoreFailure,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Column, Row, ValueRef};

pub(crate) struct MemSqliteStore(pub(crate) sqlx::SqlitePool);

impl MemSqliteStore {
    pub(crate) async fn open_registry() -> Self {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(SqliteConnectOptions::new().filename(":memory:"))
            .await
            .expect("open memory sqlite");
        fleet_storage_schema::workspace_migrations::fleet_registry_migrator()
            .run(&pool)
            .await
            .expect("migrate registry");
        Self(pool)
    }
}

impl StatementStore for MemSqliteStore {
    async fn run_batch(&self, batch: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        let mut tx = self
            .0
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|_| StoreFailure::Unavailable)?;
        let mut affected = Vec::with_capacity(batch.statements.len());
        for (index, guarded) in batch.statements.iter().enumerate() {
            let mut query = sqlx::query(guarded.statement.sql);
            for arg in &guarded.statement.args {
                query = match arg {
                    SqlValue::Null => query.bind(None::<i64>),
                    SqlValue::Integer(v) => query.bind(v.get()),
                    SqlValue::Text(v) => query.bind(v.clone()),
                    SqlValue::Blob(v) => query.bind(v.clone()),
                };
            }
            let result = query
                .execute(&mut *tx)
                .await
                .map_err(|_| StoreFailure::Unavailable)?;
            let rows = result.rows_affected();
            if !guarded.expect.admits(rows) {
                tx.rollback().await.ok();
                return Ok(BatchOutcome::GuardFailed {
                    index: u32::try_from(index).unwrap_or(u32::MAX),
                    rows_affected: rows,
                });
            }
            affected.push(rows);
        }
        tx.commit().await.map_err(|_| StoreFailure::AnswerLost)?;
        Ok(BatchOutcome::Applied {
            rows_affected: affected,
            publication: central_storage::AlarmPublication::Unchanged,
        })
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        let mut query = sqlx::query(statement.sql);
        for arg in &statement.args {
            query = match arg {
                SqlValue::Null => query.bind(None::<i64>),
                SqlValue::Integer(v) => query.bind(v.get()),
                SqlValue::Text(v) => query.bind(v.clone()),
                SqlValue::Blob(v) => query.bind(v.clone()),
            };
        }
        let rows = query
            .fetch_all(&self.0)
            .await
            .map_err(|_| StoreFailure::Unavailable)?;
        let columns = rows
            .first()
            .map(|r| r.columns().iter().map(|c| c.name().to_owned()).collect())
            .unwrap_or_default();
        let mut out_rows = Vec::with_capacity(rows.len());
        for row in rows {
            let mut vals = Vec::with_capacity(row.len());
            for i in 0..row.len() {
                let raw = row.try_get_raw(i).map_err(|_| StoreFailure::Unavailable)?;
                if raw.is_null() {
                    vals.push(SqlValue::Null);
                } else if let Ok(v) = row.try_get::<i64, _>(i) {
                    vals.push(SqlValue::Integer(
                        SafeInteger::new(v).map_err(|_| StoreFailure::Unavailable)?,
                    ));
                } else if let Ok(v) = row.try_get::<String, _>(i) {
                    vals.push(SqlValue::Text(v));
                } else if let Ok(v) = row.try_get::<Vec<u8>, _>(i) {
                    vals.push(SqlValue::Blob(v));
                } else {
                    return Err(StoreFailure::Unavailable);
                }
            }
            out_rows.push(vals);
        }
        Ok(ReadOutcome {
            columns,
            rows: out_rows,
        })
    }
}
