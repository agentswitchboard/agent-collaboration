#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Central statement and alarm storage on the organization object.

use super::{
    AlarmPolicy, Arc, DoConnection, SendFuture, SendWrapper, State, WorkspaceClock, statement_store,
};
#[cfg(feature = "test-support")]
use super::{Env, workspace_link_witness};
use central_storage::{BatchOutcome, ReadOutcome, Statement, StatementBatch, StoreFailure};
use fleet_runtime_ports::CentralStore;

pub(super) struct CentralStatements {
    #[cfg(feature = "test-support")]
    pub(super) faults: Arc<fleet_runtime::TestFaults>,
    #[cfg(feature = "test-support")]
    pub(super) zero_next_write_alarm: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(feature = "test-support")]
    pub(super) witness_env: SendWrapper<Env>,
    #[cfg(feature = "test-support")]
    pub(super) witnesses: workspace_link_witness::PendingWitnesses,
    #[cfg(feature = "test-support")]
    pub(super) crash_cut: statement_store::crash_cut::StoreCrashCutSlot,
    pub(super) connection: Arc<SendWrapper<DoConnection>>,
    pub(super) state: Arc<SendWrapper<State>>,
    pub(super) clock: WorkspaceClock,
    pub(super) decide_alarm: central_storage::EngineAlarmDecider,
}
impl CentralStore for CentralStatements {
    fn run_batch(
        &self,
        batch: StatementBatch,
    ) -> impl std::future::Future<Output = std::result::Result<BatchOutcome, StoreFailure>> + Send
    {
        SendFuture::new(async move {
            #[cfg(feature = "test-support")]
            let fault = self.faults.take_commit(&batch);
            #[cfg(feature = "test-support")]
            if let Some(result) = fault.as_ref().and_then(|fault| fault.before()) {
                return result;
            }
            #[cfg(feature = "test-support")]
            if let Some(failure) = self.faults.take_alarm_batch_failure(&batch) {
                return Err(failure);
            }
            let decide_alarm = self.engine_decider(
                !batch.statements.is_empty()
                    && matches!(batch.alarm, central_storage::AlarmUpdate::Engine(_)),
            );
            #[cfg(feature = "test-support")]
            let (decide_alarm, captured_alarm) = workspace_link_witness::capture_alarm_inputs(
                &self.witness_env,
                decide_alarm,
                &batch,
            );
            let policy =
                AlarmPolicy::Engine(self.state.storage(), self.clock.clone(), decide_alarm);
            #[cfg(feature = "test-support")]
            let result = statement_store::crash_cut::run_batch_at_armed_cut(
                &self.connection,
                batch.into(),
                policy,
                &self.crash_cut,
                &self.witness_env,
            )
            .await;
            #[cfg(not(feature = "test-support"))]
            let result = statement_store::run_batch(&self.connection, batch.into(), policy).await;
            #[cfg(feature = "test-support")]
            if let Ok(outcome) = &result {
                self.faults.record_batch(outcome);
            }
            #[cfg(feature = "test-support")]
            if let (Some(capture), Ok(BatchOutcome::Applied { publication, .. })) =
                (captured_alarm, &result)
            {
                self.witnesses.alarm_committed(capture, publication);
            }
            #[cfg(feature = "test-support")]
            if fault.is_some_and(|fault| {
                matches!(
                    fault.kind,
                    fleet_runtime::EngineCommitFaultKind::AppliedAnswerLost
                )
            }) && matches!(result, Ok(BatchOutcome::Applied { .. }))
            {
                return Err(StoreFailure::AnswerLost);
            }
            result
        })
    }
    fn read(
        &self,
        statement: Statement,
    ) -> impl std::future::Future<Output = std::result::Result<ReadOutcome, StoreFailure>> + Send
    {
        SendFuture::new(async move {
            #[cfg(feature = "test-support")]
            if let Some(failure) = self.faults.take_read_failure(&statement) {
                return Err(failure);
            }
            #[cfg(feature = "test-support")]
            let sql = statement.sql;
            let result = statement_store::read(&self.connection, statement.into()).await;
            #[cfg(feature = "test-support")]
            if let Ok(rows) = &result {
                self.faults.record_read(rows.rows.len());
            }
            #[cfg(feature = "test-support")]
            self.witnesses
                .read_completed(&self.witness_env, &self.state, sql, &result);
            result
        })
    }
    fn read_timed_due_entries(
        &self,
        query: fleet_runtime_ports::DueListQuery,
    ) -> impl std::future::Future<
        Output = std::result::Result<Vec<fleet_runtime_ports::DueEntry>, StoreFailure>,
    > + Send {
        SendFuture::new(async move {
            #[cfg(feature = "test-support")]
            if let Some(failure) = self.faults.take_due_read_failure(query.kind()) {
                return Err(failure);
            }
            let rows = statement_store::read_timed_due_entries(&self.connection, query).await?;
            #[cfg(feature = "test-support")]
            self.faults.record_read(rows.len());
            Ok(rows)
        })
    }

    fn engine_alarm_inputs(
        &self,
    ) -> impl std::future::Future<
        Output = std::result::Result<central_storage::EngineAlarmTimes, StoreFailure>,
    > + Send {
        SendFuture::new(async move { statement_store::engine_alarm_inputs(&self.connection).await })
    }
    fn published_alarm(
        &self,
    ) -> impl std::future::Future<
        Output = std::result::Result<Option<chrono::DateTime<chrono::Utc>>, StoreFailure>,
    > + Send {
        SendFuture::new(async move {
            let alarm = self
                .state
                .storage()
                .get_alarm()
                .await
                .map_err(|_| StoreFailure::Unavailable)?;
            alarm
                .map(|millis| {
                    chrono::DateTime::from_timestamp_millis(millis).ok_or_else(|| {
                        StoreFailure::Corrupt {
                            reason: central_storage::CorruptReason::BadValue {
                                column: "alarm.deadline".into(),
                            },
                        }
                    })
                })
                .transpose()
        })
    }
}
