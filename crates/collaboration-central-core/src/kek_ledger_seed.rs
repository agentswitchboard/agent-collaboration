use super::{
    ENSURE_QUOTA_ROW_SQL, KekLedgerError, KekLedgerStore, KekLedgerTestSupport, StatementStore,
    sql_u32, sql_u64,
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_runtime_ports::{Clock, IdSource};

const SEED_QUOTA_SQL: &str = "UPDATE kek_generation_reservations SET reservations_committed = ?, updated_at = ? WHERE kek_generation = ?";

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
