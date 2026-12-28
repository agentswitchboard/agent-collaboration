//! A real SQLite `CentralStore` for the MCP control plane's scenario tests:
//! the production 0001..0033 schema, foreign keys on, every batch one
//! `BEGIN IMMEDIATE` transaction whose guards roll the whole batch back, two
//! crash cuts (a failure before commit, an answer lost after commit), and one
//! interleaving seam: the next batch can be held after its caller's reads and
//! before its transaction begins, while another caller commits.
use central_engine_model::DueListQuery;
use central_storage::{
    AlarmPublication, BatchOutcome, ConstraintKind, EngineAlarmTimes, ReadOutcome, SafeInteger,
    SqlValue, Statement, StatementBatch, StoreFailure,
};
use fleet_runtime_ports::{CentralStore, DueEntry};
use sqlx::{Column, Connection, Executor, Row, SqliteConnection, TypeInfo, ValueRef};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::sync::{Mutex, oneshot};

/// The parked side of a held batch.
struct BatchGate {
    reached: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
}

/// The test's side of a held batch: wait until the batch is parked, change
/// what it read, then let it run.
struct HeldBatch {
    reached: oneshot::Receiver<()>,
    release: oneshot::Sender<()>,
}

pub(crate) struct SqliteCentral {
    connection: Mutex<SqliteConnection>,
    /// Cut 1: the next batch fails before its commit (nothing persists).
    fail_before_commit: AtomicBool,
    /// Cut 2: the next batch commits but its answer is lost.
    lose_answer_after_commit: AtomicBool,
    /// The seam: the next batch waits here before its transaction begins.
    gate: std::sync::Mutex<Option<BatchGate>>,
    /// When active, records every `Statement.sql` passed to `CentralStore::read`.
    recorded_reads: std::sync::Mutex<Option<Vec<&'static str>>>,
    pub committed_batches: AtomicUsize,
}

fn bind<'query>(
    query: sqlx::query::Query<'query, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
    value: SqlValue,
) -> sqlx::query::Query<'query, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    match value {
        SqlValue::Null => query.bind(Option::<String>::None),
        SqlValue::Integer(value) => query.bind(value.get()),
        SqlValue::Text(value) => query.bind(value),
        SqlValue::Blob(value) => query.bind(value),
    }
}

fn constraint(error: &sqlx::Error) -> Option<ConstraintKind> {
    let sqlx::Error::Database(database) = error else {
        return None;
    };
    match database.kind() {
        sqlx::error::ErrorKind::UniqueViolation => Some(ConstraintKind::Unique),
        sqlx::error::ErrorKind::ForeignKeyViolation => Some(ConstraintKind::ForeignKey),
        sqlx::error::ErrorKind::NotNullViolation => Some(ConstraintKind::NotNull),
        sqlx::error::ErrorKind::CheckViolation => Some(ConstraintKind::CheckBoolean),
        _ => None,
    }
}

impl SqliteCentral {
    pub(super) async fn migrated() -> Self {
        let mut connection = SqliteConnection::connect("sqlite::memory:").await.unwrap();
        connection.execute("PRAGMA foreign_keys=ON").await.unwrap();
        fleet_storage_schema::workspace_migrations::central_migrator()
            .run(&mut connection)
            .await
            .unwrap();
        Self::from_connection(connection)
    }

    pub(crate) fn from_connection(connection: SqliteConnection) -> Self {
        Self {
            connection: Mutex::new(connection),
            fail_before_commit: AtomicBool::new(false),
            lose_answer_after_commit: AtomicBool::new(false),
            gate: std::sync::Mutex::new(None),
            recorded_reads: std::sync::Mutex::new(None),
            committed_batches: AtomicUsize::new(0),
        }
    }

    /// Hold the next batch after its caller's reads, before it begins.
    fn hold_next_batch(&self) -> HeldBatch {
        let (reached_sender, reached) = oneshot::channel();
        let (release, release_receiver) = oneshot::channel();
        *self.gate.lock().unwrap() = Some(BatchGate {
            reached: reached_sender,
            release: release_receiver,
        });
        HeldBatch { reached, release }
    }

    /// Run `subject`; once its first batch is parked (after the subject's
    /// reads, before its transaction), run `competitor` to completion, then
    /// let the batch go. A subject that answers without ever reaching a batch
    /// drops the hold, so the test fails loudly instead of waiting forever.
    pub(super) async fn interleaved<T>(
        &self,
        subject: impl Future<Output = T>,
        competitor: impl Future<Output = ()>,
    ) -> T {
        let held = self.hold_next_batch();
        let subject = async {
            let answer = subject.await;
            self.gate.lock().unwrap().take();
            answer
        };
        let competitor = async {
            held.reached
                .await
                .expect("the subject answered without reaching a batch");
            competitor.await;
            held.release.send(()).unwrap();
        };
        tokio::join!(subject, competitor).0
    }

    /// Run raw fixture SQL.
    pub(super) async fn seed(&self, sql: &str) {
        let mut connection = self.connection.lock().await;
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(&mut *connection)
            .await
            .unwrap();
    }

    pub(super) async fn count(&self, sql: &str) -> i64 {
        let mut connection = self.connection.lock().await;
        sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql.to_owned()))
            .fetch_one(&mut *connection)
            .await
            .unwrap()
    }

    pub(super) async fn text(&self, sql: &str) -> String {
        let mut connection = self.connection.lock().await;
        sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_owned()))
            .fetch_one(&mut *connection)
            .await
            .unwrap()
    }

    /// `EXPLAIN QUERY PLAN` detail lines for one production `Statement`.
    pub(crate) async fn query_plan(&self, statement: Statement) -> Vec<String> {
        let mut connection = self.connection.lock().await;
        let sql = format!("EXPLAIN QUERY PLAN {}", statement.sql);
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
        for value in statement.args {
            query = bind(query, value);
        }
        query
            .fetch_all(&mut *connection)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect()
    }

    /// SQLite VM instructions spent by every read and batch `call` issues,
    /// for query-cost proofs. Seeding done before the call is not counted.
    pub(crate) async fn vm_steps<T>(&self, call: impl Future<Output = T>) -> (usize, T) {
        let steps = std::sync::Arc::new(AtomicUsize::new(0));
        let meter = steps.clone();
        self.connection
            .lock()
            .await
            .lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                meter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let outcome = call.await;
        self.connection
            .lock()
            .await
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        (steps.load(Ordering::Relaxed), outcome)
    }

    /// Record every SQL statement passed to `CentralStore::read` during `call`.
    pub(super) async fn record_reads<T>(
        &self,
        call: impl Future<Output = T>,
    ) -> (Vec<&'static str>, T) {
        *self.recorded_reads.lock().unwrap() = Some(Vec::new());
        let outcome = call.await;
        let reads = self
            .recorded_reads
            .lock()
            .unwrap()
            .take()
            .unwrap_or_default();
        (reads, outcome)
    }

    pub(super) fn fail_next_before_commit(&self) {
        self.fail_before_commit.store(true, Ordering::SeqCst);
    }

    pub(super) fn lose_next_answer_after_commit(&self) {
        self.lose_answer_after_commit.store(true, Ordering::SeqCst);
    }
}

impl CentralStore for SqliteCentral {
    async fn run_batch(&self, batch: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        let gate = self.gate.lock().unwrap().take();
        if let Some(gate) = gate {
            gate.reached.send(()).unwrap();
            gate.release.await.unwrap();
        }
        let mut connection = self.connection.lock().await;
        connection
            .execute("BEGIN IMMEDIATE")
            .await
            .map_err(|_| StoreFailure::Unavailable)?;
        let mut rows_affected = Vec::new();
        for (index, guarded) in batch.statements.into_iter().enumerate() {
            let index = u32::try_from(index).unwrap();
            let mut query = sqlx::query(guarded.statement.sql);
            for value in guarded.statement.args {
                query = bind(query, value);
            }
            let outcome = match query.execute(&mut *connection).await {
                Ok(done) if guarded.expect.admits(done.rows_affected()) => {
                    rows_affected.push(done.rows_affected());
                    continue;
                }
                Ok(done) => BatchOutcome::GuardFailed {
                    index,
                    rows_affected: done.rows_affected(),
                },
                Err(error) => match constraint(&error) {
                    Some(kind) => BatchOutcome::ConstraintViolated { index, kind },
                    None => panic!("statement {index} rejected: {error}"),
                },
            };
            connection.execute("ROLLBACK").await.unwrap();
            return Ok(outcome);
        }
        if self.fail_before_commit.swap(false, Ordering::SeqCst) {
            connection.execute("ROLLBACK").await.unwrap();
            return Err(StoreFailure::Unavailable);
        }
        connection
            .execute("COMMIT")
            .await
            .map_err(|_| StoreFailure::Unavailable)?;
        self.committed_batches.fetch_add(1, Ordering::SeqCst);
        if self.lose_answer_after_commit.swap(false, Ordering::SeqCst) {
            return Err(StoreFailure::AnswerLost);
        }
        Ok(BatchOutcome::Applied {
            rows_affected,
            publication: AlarmPublication::Unchanged,
        })
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        if let Some(log) = self.recorded_reads.lock().unwrap().as_mut() {
            log.push(statement.sql);
        }
        let mut connection = self.connection.lock().await;
        let mut query = sqlx::query(statement.sql);
        for value in statement.args {
            query = bind(query, value);
        }
        let fetched = query
            .fetch_all(&mut *connection)
            .await
            .unwrap_or_else(|error| panic!("read failed: {error}: {}", statement.sql));
        let columns = fetched
            .first()
            .map(|row| row.columns().iter().map(|c| c.name().to_owned()).collect())
            .unwrap_or_default();
        let rows = fetched
            .iter()
            .map(|row| {
                (0..row.columns().len())
                    .map(|index| {
                        let raw = row.try_get_raw(index).unwrap();
                        if raw.is_null() {
                            return SqlValue::Null;
                        }
                        match raw.type_info().name() {
                            "INTEGER" => SqlValue::Integer(
                                SafeInteger::new(row.get::<i64, _>(index)).unwrap(),
                            ),
                            "BLOB" => SqlValue::Blob(row.get(index)),
                            _ => SqlValue::Text(row.get(index)),
                        }
                    })
                    .collect()
            })
            .collect();
        Ok(ReadOutcome { columns, rows })
    }

    async fn read_timed_due_entries(
        &self,
        _query: DueListQuery,
    ) -> Result<Vec<DueEntry>, StoreFailure> {
        Ok(Vec::new())
    }

    async fn engine_alarm_inputs(&self) -> Result<EngineAlarmTimes, StoreFailure> {
        Err(StoreFailure::Unavailable)
    }

    async fn published_alarm(
        &self,
    ) -> Result<Option<central_engine_model::EngineTime>, StoreFailure> {
        Ok(None)
    }
}
