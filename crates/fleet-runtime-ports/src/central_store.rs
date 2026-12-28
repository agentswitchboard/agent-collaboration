//! The organization's central store: one atomic statement batch, with its alarm update.
use central_storage::{
    BatchOutcome, EngineAlarmTimes, ReadOutcome, Statement, StatementBatch, StoreFailure,
};
use std::future::Future;

pub trait CentralStore: Send + Sync + 'static {
    /// Runs every statement in one transaction; a failed guard or constraint rolls it all
    /// back. `AlarmUpdate::SetFromQuery` runs last in that transaction and sets the alarm.
    fn run_batch(
        &self,
        batch: StatementBatch,
    ) -> impl Future<Output = Result<BatchOutcome, StoreFailure>> + Send;
    fn read(
        &self,
        statement: Statement,
    ) -> impl Future<Output = Result<ReadOutcome, StoreFailure>> + Send;
    /// Executes the owner's checked due-list SELECT on this store. A row that names
    /// its subject but holds an unreadable time comes back as that subject's
    /// `DueEntry::Unreadable`; the caller decides whether it fails alone.
    fn read_timed_due_entries(
        &self,
        query: crate::DueListQuery,
    ) -> impl Future<Output = Result<Vec<crate::DueEntry>, StoreFailure>> + Send;
    fn engine_alarm_inputs(
        &self,
    ) -> impl Future<Output = Result<EngineAlarmTimes, StoreFailure>> + Send;
    /// The physical alarm actually armed, for health (P8): Cloudflare reads the
    /// Durable Object alarm, Tokio the last successfully published deadline.
    fn published_alarm(
        &self,
    ) -> impl Future<Output = Result<Option<crate::EngineTime>, StoreFailure>> + Send;
    /// Whether a failed write left the host waiting for something else than
    /// `published_alarm`. Only a new publication makes that alarm count again.
    /// A platform that fires its stored alarm by itself never waits otherwise.
    fn alarm_waits_for_publication(&self) -> bool {
        false
    }
}
