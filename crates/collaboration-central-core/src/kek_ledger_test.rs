#[cfg(feature = "test-support")]
use super::KEK_QUOTA_PER_GENERATION;
use super::{KekLedgerError, KekLedgerPort, KekLedgerStore, StatementStore};
use central_storage::{
    BatchOutcome, ReadOutcome, SafeInteger, SqlValue, Statement, StatementBatch, StoreFailure,
};
use fleet_runtime_ports::{Clock, IdSource, SyncTime};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Column, Row, ValueRef};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use uuid::Uuid;

struct FixedClock(AtomicI64);
impl Clock for FixedClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0.load(Ordering::SeqCst))
    }
}

struct SeqIds(AtomicU64);
impl IdSource for SeqIds {
    fn new_id(&self) -> Uuid {
        let n = self.0.fetch_add(1, Ordering::SeqCst);
        let ts = 1_861_920_000_000u64 + n;
        let bytes: [u8; 16] = [
            ((ts >> 40) & 0xff) as u8,
            ((ts >> 32) & 0xff) as u8,
            ((ts >> 24) & 0xff) as u8,
            ((ts >> 16) & 0xff) as u8,
            ((ts >> 8) & 0xff) as u8,
            (ts & 0xff) as u8,
            0x70,
            (n & 0xff) as u8,
            0x80,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            ((n >> 8) & 0xff) as u8,
            (n & 0xff) as u8,
        ];
        Uuid::from_bytes(bytes)
    }
}

struct MemSqliteStore(sqlx::SqlitePool);

impl MemSqliteStore {
    async fn open_ledger() -> Self {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(SqliteConnectOptions::new().filename(":memory:"))
            .await
            .expect("open memory sqlite");
        fleet_storage_schema::workspace_migrations::kek_ledger_migrator()
            .run(&pool)
            .await
            .expect("run kek_ledger migrator");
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

#[tokio::test]
async fn kek_ledger_enforces_monotonic_floor_and_exact_quota() {
    let store = MemSqliteStore::open_ledger().await;
    let clock = FixedClock(AtomicI64::new(1_861_920_000_000));
    let ids = SeqIds(AtomicU64::new(1));
    let ledger = KekLedgerStore::new(&store, &clock, &ids);

    assert_eq!(ledger.write_floor().await.expect("initial floor"), 0);
    let r1 = ledger.reserve(1).await.expect("gen 1 reserves");
    assert_eq!(r1.generation, 1);
    assert_eq!(ledger.reservations_committed(1).await.expect("count"), 1);

    // Monotonic floor raise: raising to 2 succeeds, attempting to lower to 1 keeps 2.
    assert_eq!(ledger.raise_write_floor(2).await.expect("raise 2"), 2);
    assert_eq!(ledger.raise_write_floor(1).await.expect("no lower"), 2);

    // Stale generation 1 is refused without incrementing its counter.
    assert_eq!(
        ledger.reserve(1).await.unwrap_err(),
        KekLedgerError::StaleKekWriter {
            write_generation: 1,
            write_floor_generation: 2,
        }
    );
    assert_eq!(ledger.reservations_committed(1).await.expect("still 1"), 1);

    // Generation 2 succeeds.
    assert_eq!(ledger.reserve(2).await.expect("gen 2").generation, 2);
    assert_eq!(ledger.reservations_committed(2).await.expect("count 2"), 1);
}

#[cfg(feature = "test-support")]
#[tokio::test]
async fn kek_ledger_quota_refuses_at_exact_2_to_28_ceiling() {
    use super::KekLedgerTestSupport as _;
    let store = MemSqliteStore::open_ledger().await;
    let clock = FixedClock(AtomicI64::new(1_861_920_000_000));
    let ids = SeqIds(AtomicU64::new(1));
    let ledger = KekLedgerStore::new(&store, &clock, &ids);

    ledger
        .seed_reservation_count(3, KEK_QUOTA_PER_GENERATION - 1)
        .await
        .expect("seed Q-1");
    let last = ledger.reserve(3).await.expect("last slot succeeds");
    assert_eq!(last.generation, 3);
    assert_eq!(
        ledger.reservations_committed(3).await.expect("count"),
        KEK_QUOTA_PER_GENERATION
    );
    assert_eq!(
        ledger.reserve(3).await.unwrap_err(),
        KekLedgerError::KekQuotaExhausted { generation: 3 }
    );
    assert_eq!(
        ledger.reservations_committed(3).await.expect("unchanged"),
        KEK_QUOTA_PER_GENERATION
    );
}
