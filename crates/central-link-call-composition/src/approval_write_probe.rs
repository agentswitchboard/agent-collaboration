//! Observe a single host approval loan and reject one completed write in tests.
use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};

use central_storage::StoreFailure;
use futures_util::{future::BoxFuture, stream::BoxStream};
use sqlx_core::{
    Either, Error,
    database::Database,
    describe::Describe,
    error::BoxDynError,
    executor::{Execute, Executor},
    sql_str::SqlStr,
};

type WriteTrace = Vec<(usize, String)>;

#[derive(Clone, Debug, Default)]
pub struct ApprovalWriteProbe(Arc<Mutex<ProbeState>>);

#[derive(Debug, Default)]
struct ProbeState {
    lose_commit_reply: bool,
    next: Option<(Option<NonZeroUsize>, StoreFailure)>,
    trace: Option<Arc<Mutex<WriteTrace>>>,
    counts: Option<Arc<Mutex<(usize, usize)>>>,
}

impl ApprovalWriteProbe {
    /// Drop the acknowledgement after commit and trace the next loan, which must
    /// read the debt without writing another answer.
    pub fn lose_next_commit_reply(&self) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.lose_commit_reply = true;
        state.trace = None;
    }

    pub fn take_commit_loss(&self) -> bool {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !std::mem::take(&mut state.lose_commit_reply) {
            return false;
        }
        state.next = Some((None, StoreFailure::Unavailable));
        true
    }

    pub fn arm(&self, fail_after: Option<NonZeroUsize>) {
        self.arm_failure(fail_after, StoreFailure::Unavailable);
    }

    pub fn arm_failure(&self, fail_after: Option<NonZeroUsize>, failure: StoreFailure) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.next = Some((fail_after, failure));
        state.trace = None;
    }

    /// Count all loans in a measured interval, including writes through the SQLx executor.
    pub fn write_and_alarm_counts(&self) -> (usize, usize) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *state
            .counts
            .get_or_insert_default()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn record_alarm_publication(&self) {
        let state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(counts) = &state.counts {
            counts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .1 += 1;
        }
    }

    pub fn begin_loan(&self) -> Option<ApprovalWriteLoan> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let armed = state.next.take();
        if armed.is_none() && state.counts.is_none() {
            return None;
        }
        let trace = armed.as_ref().map(|_| Arc::new(Mutex::new(Vec::new())));
        if trace.is_some() {
            state.trace.clone_from(&trace);
        }
        Some(ApprovalWriteLoan {
            cut: armed.and_then(|(cut, failure)| cut.map(|n| (n, failure))),
            trace,
            counts: state.counts.clone(),
        })
    }

    pub fn trace(&self) -> Option<WriteTrace> {
        let state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let trace = state.trace.as_ref()?;
        Some(
            trace
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        )
    }
}

#[derive(Debug)]
pub struct ApprovalWriteLoan {
    cut: Option<(NonZeroUsize, StoreFailure)>,
    trace: Option<Arc<Mutex<WriteTrace>>>,
    counts: Option<Arc<Mutex<(usize, usize)>>>,
}

impl ApprovalWriteLoan {
    pub fn after_statement(&self, statement: &str) -> Result<(), StoreFailure> {
        if let Some(counts) = &self.counts {
            counts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0 += 1;
        }
        let Some(trace) = &self.trace else {
            return Ok(());
        };
        let mut trace = trace
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ordinal = trace.len() + 1;
        let label = statement
            .split_whitespace()
            .take(6)
            .collect::<Vec<_>>()
            .join(" ");
        trace.push((ordinal, label));
        if let Some((cut, failure)) = &self.cut
            && cut.get() == ordinal
        {
            return Err(failure.clone());
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct ProbedApprovalExecutor<'loan, Inner> {
    executor: Inner,
    loan: Option<&'loan ApprovalWriteLoan>,
}

impl<'loan, Inner> ProbedApprovalExecutor<'loan, Inner> {
    pub fn new(executor: Inner, loan: Option<&'loan ApprovalWriteLoan>) -> Self {
        Self { executor, loan }
    }
}

struct LabeledQuery<Query> {
    query: Query,
    label: Arc<Mutex<Option<SqlStr>>>,
}

impl<'query, Query: Execute<'query, Db>, Db: Database> Execute<'query, Db> for LabeledQuery<Query> {
    fn sql(self) -> SqlStr {
        let sql = self.query.sql();
        *self
            .label
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sql.clone());
        sql
    }

    fn statement(&self) -> Option<&Db::Statement> {
        self.query.statement()
    }

    fn take_arguments(&mut self) -> Result<Option<Db::Arguments>, BoxDynError> {
        self.query.take_arguments()
    }

    fn persistent(&self) -> bool {
        self.query.persistent()
    }
}

impl<'connection, Inner: Executor<'connection> + 'connection> Executor<'connection>
    for ProbedApprovalExecutor<'connection, Inner>
{
    type Database = Inner::Database;

    fn execute<'out, 'query: 'out, Query>(
        self,
        query: Query,
    ) -> BoxFuture<'out, Result<<Self::Database as Database>::QueryResult, Error>>
    where
        'connection: 'out,
        Query: 'query + Execute<'query, Self::Database>,
    {
        let Some(loan) = self.loan else {
            return self.executor.execute(query);
        };
        Box::pin(async move {
            let label = Arc::new(Mutex::new(None));
            let result = self
                .executor
                .execute(LabeledQuery {
                    query,
                    label: label.clone(),
                })
                .await?;
            let label = label
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let sql = label
                .as_ref()
                .ok_or_else(|| Error::Protocol("approval test write lacked SQL".into()))?;
            loan.after_statement(sql.as_str())
                .map_err(|_| Error::Protocol("approval test write rejected".into()))?;
            Ok(result)
        })
    }

    fn fetch_many<'out, 'query: 'out, Query>(
        self,
        query: Query,
    ) -> BoxStream<
        'out,
        Result<
            Either<<Self::Database as Database>::QueryResult, <Self::Database as Database>::Row>,
            Error,
        >,
    >
    where
        'connection: 'out,
        Query: 'query + Execute<'query, Self::Database>,
    {
        self.executor.fetch_many(query)
    }

    fn fetch_optional<'out, 'query: 'out, Query>(
        self,
        query: Query,
    ) -> BoxFuture<'out, Result<Option<<Self::Database as Database>::Row>, Error>>
    where
        'connection: 'out,
        Query: 'query + Execute<'query, Self::Database>,
    {
        self.executor.fetch_optional(query)
    }

    fn prepare_with<'out>(
        self,
        sql: SqlStr,
        parameters: &'out [<Self::Database as Database>::TypeInfo],
    ) -> BoxFuture<'out, Result<<Self::Database as Database>::Statement, Error>>
    where
        'connection: 'out,
    {
        self.executor.prepare_with(sql, parameters)
    }

    fn describe<'out>(self, sql: SqlStr) -> BoxFuture<'out, Result<Describe<Self::Database>, Error>>
    where
        'connection: 'out,
    {
        self.executor.describe(sql)
    }
}
