//! Separate-restore-domain KEK ledger (`KekLedger`, Track 1 v5 §4.6).
//!
//! Lives in `<central root>/fleet_registry.sqlite` on Tokio and `FleetRegistryObject`
//! (`FLEET_REGISTRY`, name `"global"`) on Cloudflare; never inside an `<org>.sqlite`.
//! Owns the monotonic global `write_floor_generation` and per-generation
//! committed reservation counter (`Q_KEK = 2^28`).

use central_storage::{
    AlarmUpdate, BatchOutcome, CorruptReason, GuardedStatement, ReadOutcome, RowExpectation,
    SafeInteger, SqlValue, Statement, StatementBatch, StoreFailure,
};
use chrono::{DateTime, SecondsFormat};
use fleet_runtime_ports::{CentralStore, Clock, IdSource};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::ops::ControlFlow;

/// Exact SP 800-38D reservation ceiling per KEK generation: `2^28 = 268,435,456`
/// (16x below the `2^32` AES-GCM per-key limit).
pub const KEK_QUOTA_PER_GENERATION: u64 = 1 << 28;

/// Minimal atomic statement execution surface shared by Tokio `ObjectStorage` /
/// `SqliteObjectStore` and Cloudflare `DoConnection` / `CentralStatements`.
pub trait StatementStore: Send + Sync {
    fn run_batch(
        &self,
        batch: StatementBatch,
    ) -> impl Future<Output = Result<BatchOutcome, StoreFailure>> + Send;

    fn read(
        &self,
        statement: Statement,
    ) -> impl Future<Output = Result<ReadOutcome, StoreFailure>> + Send;
}

/// Operations available inside ONE serialized owning-store write transaction
/// (Tokio: write-order lock + `BEGIN IMMEDIATE`; Cloudflare: `Storage::transaction`).
pub trait SerializedStoreTx: Send {
    fn read(
        &mut self,
        statement: Statement,
    ) -> impl Future<Output = Result<ReadOutcome, StoreFailure>> + Send;

    fn execute(
        &mut self,
        statement: Statement,
    ) -> impl Future<Output = Result<u64, StoreFailure>> + Send;
}

/// Owned read/check/write work executed inside one serialized owning-store
/// transaction. Returning `Ok(ControlFlow::Continue(applied))` commits;
/// returning `Ok(ControlFlow::Break(rejected))` or `Err(failure)` rolls back.
pub trait SerializedTxWork<Applied, Rejected>: Send + 'static {
    fn run<Tx: SerializedStoreTx>(
        self,
        tx: &mut Tx,
    ) -> impl Future<Output = Result<ControlFlow<Rejected, Applied>, StoreFailure>> + Send;
}

/// Owning store that executes multi-step read/check/write work atomically
/// inside one serialized write transaction (Track 1 v5 §5 Reserve & Release).
pub trait SerializedTransactionStore: StatementStore {
    fn run_serialized<Applied, Rejected, Work>(
        &self,
        work: Work,
    ) -> impl Future<Output = Result<ControlFlow<Rejected, Applied>, StoreFailure>> + Send
    where
        Applied: Send + 'static,
        Rejected: Send + 'static,
        Work: SerializedTxWork<Applied, Rejected>;
}

/// Adapts any `CentralStore` into a `StatementStore`.
#[derive(Clone, Copy)]
pub struct CentralStatementStore<'a, C>(pub &'a C);

impl<C: CentralStore> StatementStore for CentralStatementStore<'_, C> {
    fn run_batch(
        &self,
        batch: StatementBatch,
    ) -> impl Future<Output = Result<BatchOutcome, StoreFailure>> + Send {
        self.0.run_batch(batch)
    }

    fn read(
        &self,
        statement: Statement,
    ) -> impl Future<Output = Result<ReadOutcome, StoreFailure>> + Send {
        self.0.read(statement)
    }
}

/// A committed ledger reservation returned before any encryption occurs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KekReservation {
    pub generation: u32,
    pub reservation_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum KekLedgerError {
    #[error(
        "stale KEK writer: write generation {write_generation} is below floor {write_floor_generation}"
    )]
    #[serde(rename_all = "camelCase")]
    StaleKekWriter {
        write_generation: u32,
        write_floor_generation: u32,
    },
    #[error("KEK generation {generation} exhausted its 2^28 reservation quota")]
    #[serde(rename_all = "camelCase")]
    KekQuotaExhausted { generation: u32 },
    #[error("KEK ledger storage failure: {failure}")]
    #[serde(rename_all = "camelCase")]
    Store { failure: StoreFailure },
}

impl From<StoreFailure> for KekLedgerError {
    fn from(failure: StoreFailure) -> Self {
        Self::Store { failure }
    }
}

/// Port to the separate-restore-domain KEK ledger (Tokio SQLite file or
/// Cloudflare `FleetRegistryObject` DO).
pub trait KekLedgerPort: Send + Sync {
    fn reserve(
        &self,
        write_generation: u32,
    ) -> impl Future<Output = Result<KekReservation, KekLedgerError>> + Send;

    fn raise_write_floor(
        &self,
        generation: u32,
    ) -> impl Future<Output = Result<u32, KekLedgerError>> + Send;

    fn write_floor(&self) -> impl Future<Output = Result<u32, KekLedgerError>> + Send;

    fn reservations_committed(
        &self,
        generation: u32,
    ) -> impl Future<Output = Result<u64, KekLedgerError>> + Send;
}

/// Test-only quota seeding extension trait (absent from production builds).
#[cfg(feature = "test-support")]
pub trait KekLedgerTestSupport: KekLedgerPort {
    fn seed_reservation_count(
        &self,
        generation: u32,
        count: u64,
    ) -> impl Future<Output = Result<(), KekLedgerError>> + Send;
}

const ENSURE_FLOOR_ROW_SQL: &str = "INSERT OR IGNORE INTO kek_ledger_floor (id, singleton_slot, write_floor_generation, created_at, updated_at) VALUES (?, 'global', ?, ?, ?)";
const GUARD_FLOOR_SQL: &str = "UPDATE kek_ledger_floor SET updated_at = ? WHERE singleton_slot = 'global' AND write_floor_generation <= ?";
const RAISE_FLOOR_SQL: &str = "UPDATE kek_ledger_floor SET write_floor_generation = MAX(write_floor_generation, ?), updated_at = ? WHERE singleton_slot = 'global'";
const READ_FLOOR_SQL: &str =
    "SELECT write_floor_generation FROM kek_ledger_floor WHERE singleton_slot = 'global'";

const ENSURE_QUOTA_ROW_SQL: &str = "INSERT OR IGNORE INTO kek_generation_reservations (id, kek_generation, reservations_committed, created_at, updated_at) VALUES (?, ?, ?, ?, ?)";
const INCREMENT_QUOTA_SQL: &str = "UPDATE kek_generation_reservations SET reservations_committed = reservations_committed + 1, updated_at = ? WHERE kek_generation = ? AND reservations_committed < ?";
const READ_QUOTA_SQL: &str =
    "SELECT reservations_committed FROM kek_generation_reservations WHERE kek_generation = ?";
#[cfg(feature = "test-support")]
const SEED_QUOTA_SQL: &str = "UPDATE kek_generation_reservations SET reservations_committed = ?, updated_at = ? WHERE kek_generation = ?";

/// Shared SQL implementation of `KekLedgerPort` over any `StatementStore`.
pub struct KekLedgerStore<'a, S, C, I> {
    store: &'a S,
    clock: &'a C,
    ids: &'a I,
}

impl<'a, S, C, I> KekLedgerStore<'a, S, C, I>
where
    S: StatementStore,
    C: Clock,
    I: IdSource,
{
    #[must_use]
    pub const fn new(store: &'a S, clock: &'a C, ids: &'a I) -> Self {
        Self { store, clock, ids }
    }

    fn timestamp(&self) -> Result<String, StoreFailure> {
        format_rfc3339_millis(self.clock.now().unix_millis())
    }
}

impl<S, C, I> KekLedgerPort for KekLedgerStore<'_, S, C, I>
where
    S: StatementStore,
    C: Clock,
    I: IdSource,
{
    async fn reserve(&self, write_generation: u32) -> Result<KekReservation, KekLedgerError> {
        if write_generation == 0 {
            let floor = self.write_floor().await?;
            return Err(KekLedgerError::StaleKekWriter {
                write_generation: 0,
                write_floor_generation: floor,
            });
        }
        let now = self.timestamp()?;
        let floor_id = self.ids.new_id().hyphenated().to_string();
        let quota_id = self.ids.new_id().hyphenated().to_string();
        let reservation_id = self.ids.new_id().hyphenated().to_string();
        let gen_sql = sql_u32(write_generation)?;
        let quota_limit_sql = sql_u64(KEK_QUOTA_PER_GENERATION)?;

        let batch = StatementBatch {
            statements: vec![
                GuardedStatement {
                    statement: Statement {
                        sql: ENSURE_FLOOR_ROW_SQL,
                        args: vec![
                            SqlValue::Text(floor_id),
                            sql_u32(0)?,
                            SqlValue::Text(now.clone()),
                            SqlValue::Text(now.clone()),
                        ],
                    },
                    expect: RowExpectation::Any,
                },
                GuardedStatement {
                    statement: Statement {
                        sql: GUARD_FLOOR_SQL,
                        args: vec![SqlValue::Text(now.clone()), gen_sql.clone()],
                    },
                    expect: RowExpectation::Exactly(1),
                },
                GuardedStatement {
                    statement: Statement {
                        sql: ENSURE_QUOTA_ROW_SQL,
                        args: vec![
                            SqlValue::Text(quota_id),
                            gen_sql.clone(),
                            sql_u64(0)?,
                            SqlValue::Text(now.clone()),
                            SqlValue::Text(now.clone()),
                        ],
                    },
                    expect: RowExpectation::Any,
                },
                GuardedStatement {
                    statement: Statement {
                        sql: INCREMENT_QUOTA_SQL,
                        args: vec![SqlValue::Text(now), gen_sql, quota_limit_sql],
                    },
                    expect: RowExpectation::Exactly(1),
                },
            ],
            alarm: AlarmUpdate::Unchanged,
        };

        match self.store.run_batch(batch).await? {
            BatchOutcome::Applied { .. } => Ok(KekReservation {
                generation: write_generation,
                reservation_id,
            }),
            BatchOutcome::GuardFailed { index: 1, .. } => {
                let floor = self.write_floor().await?;
                Err(KekLedgerError::StaleKekWriter {
                    write_generation,
                    write_floor_generation: floor,
                })
            }
            BatchOutcome::GuardFailed { index: 3, .. } => Err(KekLedgerError::KekQuotaExhausted {
                generation: write_generation,
            }),
            BatchOutcome::GuardFailed { .. }
            | BatchOutcome::ConstraintViolated { .. }
            | BatchOutcome::StatementRejected { .. } => Err(KekLedgerError::Store {
                failure: StoreFailure::Unavailable,
            }),
        }
    }

    async fn raise_write_floor(&self, generation: u32) -> Result<u32, KekLedgerError> {
        let now = self.timestamp()?;
        let floor_id = self.ids.new_id().hyphenated().to_string();
        let gen_sql = sql_u32(generation)?;
        let batch = StatementBatch {
            statements: vec![
                GuardedStatement {
                    statement: Statement {
                        sql: ENSURE_FLOOR_ROW_SQL,
                        args: vec![
                            SqlValue::Text(floor_id),
                            gen_sql.clone(),
                            SqlValue::Text(now.clone()),
                            SqlValue::Text(now.clone()),
                        ],
                    },
                    expect: RowExpectation::Any,
                },
                GuardedStatement {
                    statement: Statement {
                        sql: RAISE_FLOOR_SQL,
                        args: vec![gen_sql, SqlValue::Text(now)],
                    },
                    expect: RowExpectation::Exactly(1),
                },
            ],
            alarm: AlarmUpdate::Unchanged,
        };
        match self.store.run_batch(batch).await? {
            BatchOutcome::Applied { .. } => self.write_floor().await,
            BatchOutcome::GuardFailed { .. }
            | BatchOutcome::ConstraintViolated { .. }
            | BatchOutcome::StatementRejected { .. } => Err(KekLedgerError::Store {
                failure: StoreFailure::Unavailable,
            }),
        }
    }

    async fn write_floor(&self) -> Result<u32, KekLedgerError> {
        let outcome = self
            .store
            .read(Statement {
                sql: READ_FLOOR_SQL,
                args: Vec::new(),
            })
            .await?;
        let Some(row) = outcome.rows.first() else {
            return Ok(0);
        };
        Ok(decode_u32_col(row.first(), "write_floor_generation")?)
    }

    async fn reservations_committed(&self, generation: u32) -> Result<u64, KekLedgerError> {
        let outcome = self
            .store
            .read(Statement {
                sql: READ_QUOTA_SQL,
                args: vec![sql_u32(generation)?],
            })
            .await?;
        let Some(row) = outcome.rows.first() else {
            return Ok(0);
        };
        Ok(decode_u64_col(row.first(), "reservations_committed")?)
    }
}

#[cfg(feature = "test-support")]
impl<S, C, I> KekLedgerTestSupport for KekLedgerStore<'_, S, C, I>
where
    S: StatementStore,
    C: Clock,
    I: IdSource,
{
    async fn seed_reservation_count(
        &self,
        generation: u32,
        count: u64,
    ) -> Result<(), KekLedgerError> {
        let now = self.timestamp()?;
        let row_id = self.ids.new_id().hyphenated().to_string();
        let gen_sql = sql_u32(generation)?;
        let count_sql = sql_u64(count)?;
        let batch = StatementBatch {
            statements: vec![
                GuardedStatement {
                    statement: Statement {
                        sql: ENSURE_QUOTA_ROW_SQL,
                        args: vec![
                            SqlValue::Text(row_id),
                            gen_sql.clone(),
                            count_sql.clone(),
                            SqlValue::Text(now.clone()),
                            SqlValue::Text(now.clone()),
                        ],
                    },
                    expect: RowExpectation::Any,
                },
                GuardedStatement {
                    statement: Statement {
                        sql: SEED_QUOTA_SQL,
                        args: vec![count_sql, SqlValue::Text(now), gen_sql],
                    },
                    expect: RowExpectation::Exactly(1),
                },
            ],
            alarm: AlarmUpdate::Unchanged,
        };
        match self.store.run_batch(batch).await? {
            BatchOutcome::Applied { .. } => Ok(()),
            BatchOutcome::GuardFailed { .. }
            | BatchOutcome::ConstraintViolated { .. }
            | BatchOutcome::StatementRejected { .. } => Err(KekLedgerError::Store {
                failure: StoreFailure::Unavailable,
            }),
        }
    }
}

pub(crate) fn format_rfc3339_millis(unix_millis: i64) -> Result<String, StoreFailure> {
    DateTime::from_timestamp_millis(unix_millis)
        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Millis, true))
        .ok_or_else(|| StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: "timestamp".to_owned(),
            },
        })
}

pub(crate) fn sql_u32(value: u32) -> Result<SqlValue, StoreFailure> {
    let raw = i64::from(value);
    SafeInteger::new(raw)
        .map(SqlValue::Integer)
        .map_err(|_| StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: "generation".to_owned(),
            },
        })
}

pub(crate) fn sql_u64(value: u64) -> Result<SqlValue, StoreFailure> {
    let raw = i64::try_from(value).map_err(|_| StoreFailure::Corrupt {
        reason: CorruptReason::BadValue {
            column: "counter".to_owned(),
        },
    })?;
    SafeInteger::new(raw)
        .map(SqlValue::Integer)
        .map_err(|_| StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: "counter".to_owned(),
            },
        })
}

pub(crate) fn sql_i64(value: i64, column: &str) -> Result<SqlValue, StoreFailure> {
    SafeInteger::new(value)
        .map(SqlValue::Integer)
        .map_err(|_| StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: column.to_owned(),
            },
        })
}

pub(crate) fn decode_u32_col(value: Option<&SqlValue>, column: &str) -> Result<u32, StoreFailure> {
    match value {
        Some(SqlValue::Integer(int)) => {
            u32::try_from(int.get()).map_err(|_| StoreFailure::Corrupt {
                reason: CorruptReason::BadValue {
                    column: column.to_owned(),
                },
            })
        }
        Some(_) => Err(StoreFailure::Corrupt {
            reason: CorruptReason::UnknownKind {
                column: column.to_owned(),
            },
        }),
        None => Err(StoreFailure::Corrupt {
            reason: CorruptReason::MissingColumn {
                column: column.to_owned(),
            },
        }),
    }
}

pub(crate) fn decode_u64_col(value: Option<&SqlValue>, column: &str) -> Result<u64, StoreFailure> {
    match value {
        Some(SqlValue::Integer(int)) => {
            u64::try_from(int.get()).map_err(|_| StoreFailure::Corrupt {
                reason: CorruptReason::BadValue {
                    column: column.to_owned(),
                },
            })
        }
        Some(_) => Err(StoreFailure::Corrupt {
            reason: CorruptReason::UnknownKind {
                column: column.to_owned(),
            },
        }),
        None => Err(StoreFailure::Corrupt {
            reason: CorruptReason::MissingColumn {
                column: column.to_owned(),
            },
        }),
    }
}

pub(crate) fn decode_bool_col(
    value: Option<&SqlValue>,
    column: &str,
) -> Result<bool, StoreFailure> {
    match value {
        Some(SqlValue::Integer(int)) if int.get() == 0 => Ok(false),
        Some(SqlValue::Integer(int)) if int.get() == 1 => Ok(true),
        Some(SqlValue::Integer(_)) => Err(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: column.to_owned(),
            },
        }),
        Some(_) => Err(StoreFailure::Corrupt {
            reason: CorruptReason::UnknownKind {
                column: column.to_owned(),
            },
        }),
        None => Err(StoreFailure::Corrupt {
            reason: CorruptReason::MissingColumn {
                column: column.to_owned(),
            },
        }),
    }
}

pub(crate) fn decode_text_col(
    value: Option<&SqlValue>,
    column: &str,
) -> Result<String, StoreFailure> {
    match value {
        Some(SqlValue::Text(text)) => Ok(text.clone()),
        Some(_) => Err(StoreFailure::Corrupt {
            reason: CorruptReason::UnknownKind {
                column: column.to_owned(),
            },
        }),
        None => Err(StoreFailure::Corrupt {
            reason: CorruptReason::MissingColumn {
                column: column.to_owned(),
            },
        }),
    }
}

pub(crate) fn decode_opt_text_col(
    value: Option<&SqlValue>,
    column: &str,
) -> Result<Option<String>, StoreFailure> {
    match value {
        Some(SqlValue::Null) => Ok(None),
        Some(SqlValue::Text(text)) => Ok(Some(text.clone())),
        Some(_) => Err(StoreFailure::Corrupt {
            reason: CorruptReason::UnknownKind {
                column: column.to_owned(),
            },
        }),
        None => Err(StoreFailure::Corrupt {
            reason: CorruptReason::MissingColumn {
                column: column.to_owned(),
            },
        }),
    }
}

pub(crate) fn decode_blob_col(
    value: Option<&SqlValue>,
    column: &str,
) -> Result<Vec<u8>, StoreFailure> {
    match value {
        Some(SqlValue::Blob(bytes)) => Ok(bytes.clone()),
        Some(_) => Err(StoreFailure::Corrupt {
            reason: CorruptReason::UnknownKind {
                column: column.to_owned(),
            },
        }),
        None => Err(StoreFailure::Corrupt {
            reason: CorruptReason::MissingColumn {
                column: column.to_owned(),
            },
        }),
    }
}

pub(crate) fn decode_i64_col(value: Option<&SqlValue>, column: &str) -> Result<i64, StoreFailure> {
    match value {
        Some(SqlValue::Integer(int)) => Ok(int.get()),
        Some(_) => Err(StoreFailure::Corrupt {
            reason: CorruptReason::UnknownKind {
                column: column.to_owned(),
            },
        }),
        None => Err(StoreFailure::Corrupt {
            reason: CorruptReason::MissingColumn {
                column: column.to_owned(),
            },
        }),
    }
}

pub(crate) fn decode_opt_i64_col(
    value: Option<&SqlValue>,
    column: &str,
) -> Result<Option<i64>, StoreFailure> {
    match value {
        Some(SqlValue::Null) => Ok(None),
        Some(SqlValue::Integer(int)) => Ok(Some(int.get())),
        Some(_) => Err(StoreFailure::Corrupt {
            reason: CorruptReason::UnknownKind {
                column: column.to_owned(),
            },
        }),
        None => Err(StoreFailure::Corrupt {
            reason: CorruptReason::MissingColumn {
                column: column.to_owned(),
            },
        }),
    }
}

#[cfg(test)]
#[path = "kek_ledger_test.rs"]
mod tests;
