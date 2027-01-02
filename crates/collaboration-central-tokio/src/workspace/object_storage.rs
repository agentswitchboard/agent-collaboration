use super::{
    BatchOutcome, CentralStore, ObjectStorage, ReadOutcome, Statement, StatementBatch, StoreFailure,
};
impl CentralStore for ObjectStorage {
    async fn run_batch(&self, batch: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        ObjectStorage::run_batch(self, batch).await
    }
    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        ObjectStorage::read(self, statement).await
    }
    async fn read_timed_due_entries(
        &self,
        query: fleet_runtime_ports::DueListQuery,
    ) -> Result<Vec<fleet_runtime_ports::DueEntry>, StoreFailure> {
        ObjectStorage::read_timed_due_entries(self, query).await
    }

    async fn engine_alarm_inputs(&self) -> Result<central_storage::EngineAlarmTimes, StoreFailure> {
        ObjectStorage::engine_alarm_inputs(self).await
    }

    async fn published_alarm(&self) -> Result<Option<chrono::DateTime<chrono::Utc>>, StoreFailure> {
        ObjectStorage::published_alarm(self)
    }

    fn alarm_waits_for_publication(&self) -> bool {
        ObjectStorage::alarm_waits_for_publication(self)
    }
}
