use crate::{
    statement_store::{self, AlarmPolicy, WorkerExecutorLender},
    worker_clock::WorkspaceClock,
};
use central_link_call_composition::{
    ApprovalAlarmPublication, ApprovalStatementLoan, ApprovalTransactionFailure,
    ApprovalTransactionFuture, CommittedApprovalApply, OrganizationApprovalTransactions,
    OrganizationLoan,
};
#[cfg(feature = "test-support")]
use central_link_call_composition::{
    ApprovalWriteLoan, ApprovalWriteProbe, ProbedApprovalExecutor,
};
use central_storage::{EngineAlarmDecider, ReadOutcome, Statement, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{Clock, SyncTime};
use sqlx_core::{database::Database, executor::Executor};
use sqlx_durable_object::{Do, DoConnection, DoTransaction};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use worker::{State, send::SendWrapper};

pub(super) struct WorkerApprovalTransactions {
    pub(super) connection: Arc<SendWrapper<DoConnection>>,
    pub(super) state: Arc<SendWrapper<State>>,
    pub(super) clock: WorkspaceClock,
    pub(super) decide_alarm: EngineAlarmDecider,
    #[cfg(feature = "test-support")]
    pub(super) fail_after_write: Arc<AtomicBool>,
    #[cfg(feature = "test-support")]
    pub(super) approval_write_probe: ApprovalWriteProbe,
}

pub(super) struct WorkerApprovalLoan<'connection> {
    transaction: &'connection DoTransaction,
    wrote: &'connection AtomicBool,
    /// Set by an admitted apply that changed due rows through the executor.
    alarm_dirty: &'connection AtomicBool,
    clock: &'connection WorkspaceClock,
    #[cfg(feature = "test-support")]
    write_probe: Option<ApprovalWriteLoan>,
}

impl CentralTransaction for WorkerApprovalLoan<'_> {
    type Database = Do;

    fn executor(&mut self) -> impl Executor<'_, Database = Do> {
        let executor = self.transaction;
        #[cfg(feature = "test-support")]
        let executor = ProbedApprovalExecutor::new(executor, self.write_probe.as_ref());
        executor
    }

    fn rows_affected(result: <Do as Database>::QueryResult) -> u64 {
        WorkerExecutorLender::<DoTransaction>::rows_affected(result)
    }
}

impl ApprovalStatementLoan for WorkerApprovalLoan<'_> {
    fn sample_time(&self) -> Result<SyncTime, StoreFailure> {
        Ok(self.clock.now())
    }

    async fn read_lent(&mut self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        statement_store::read_lent_approval_statement(self.transaction, statement).await
    }

    async fn execute_lent(&mut self, statement: Statement) -> Result<u64, StoreFailure> {
        #[cfg(feature = "test-support")]
        let sql = statement.sql;
        let rows =
            statement_store::execute_lent_approval_statement(self.transaction, statement).await?;
        self.wrote.store(true, Ordering::Relaxed);
        #[cfg(feature = "test-support")]
        if let Some(probe) = &self.write_probe {
            probe.after_statement(sql)?;
        }
        Ok(rows)
    }

    fn mark_engine_alarm_dirty(&mut self) {
        self.alarm_dirty.store(true, Ordering::Relaxed);
    }
}

impl OrganizationApprovalTransactions for WorkerApprovalTransactions {
    type Transaction<'connection> = OrganizationLoan<WorkerApprovalLoan<'connection>>;

    async fn apply_approval<Output: Send + 'static>(
        &self,
        organization: OrganizationId,
        alarm: ApprovalAlarmPublication,
        apply: impl for<'loan, 'connection> FnOnce(
            &'loan mut Self::Transaction<'connection>,
        ) -> ApprovalTransactionFuture<'loan, Output>
        + Send
        + 'static,
    ) -> Result<CommittedApprovalApply<Output>, ApprovalTransactionFailure> {
        let policy = AlarmPolicy::Engine(
            self.state.storage(),
            self.clock.clone(),
            self.decide_alarm.clone(),
        );
        #[cfg(feature = "test-support")]
        let fail_after_write = self.fail_after_write.clone();
        #[cfg(feature = "test-support")]
        let approval_write_probe = self.approval_write_probe.clone();
        let clock = self.clock.clone();
        self.connection
            .transaction(move |transaction| async move {
                let wrote = AtomicBool::new(false);
                let alarm_dirty = AtomicBool::new(false);
                let mut loan = OrganizationLoan::verify(
                    WorkerApprovalLoan {
                        transaction: &transaction,
                        wrote: &wrote,
                        alarm_dirty: &alarm_dirty,
                        #[cfg(feature = "test-support")]
                        write_probe: approval_write_probe.begin_loan(),
                        clock: &clock,
                    },
                    &organization,
                )
                .await
                .map_err(|failure| WorkerApprovalAbort::Applying(failure.into()))?;
                let result = apply(&mut loan).await.map_err(|failure| {
                    WorkerApprovalAbort::Applying(ApprovalTransactionFailure::RolledBack(failure))
                })?;
                drop(loan);
                let wrote = wrote.into_inner();
                #[cfg(feature = "test-support")]
                if wrote && fail_after_write.swap(false, Ordering::AcqRel) {
                    return Err(WorkerApprovalAbort::Applying(
                        ApprovalTransactionFailure::fixture_rejected_write(),
                    ));
                }
                if (wrote || alarm_dirty.into_inner()) && alarm.publishes_with_commit() {
                    #[cfg(feature = "test-support")]
                    approval_write_probe.record_alarm_publication();
                    statement_store::publish_approval_alarm(&transaction, policy)
                        .await
                        .map_err(|failure| WorkerApprovalAbort::Applying(failure.into()))?;
                }
                Ok(result)
            })
            .await
            .map(|output| CommittedApprovalApply {
                output,
                publication_failure: None,
            })
            .map_err(|failure| match failure {
                WorkerApprovalAbort::Applying(failure) => failure,
                WorkerApprovalAbort::Commit => StoreFailure::AnswerLost.into(),
            })
    }
}

enum WorkerApprovalAbort {
    Applying(ApprovalTransactionFailure),
    Commit,
}

impl From<sqlx_core::Error> for WorkerApprovalAbort {
    fn from(_: sqlx_core::Error) -> Self {
        Self::Commit
    }
}
