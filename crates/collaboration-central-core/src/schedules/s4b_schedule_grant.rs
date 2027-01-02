use central_engine_model::EngineTime;
use central_storage::StoreFailure;
pub trait ScheduleGrantIssuer: Send + Sync {
    fn issue(
        &self,
        facts: fleet_schedules::FreshLaunchFacts,
        now: EngineTime,
    ) -> Result<PendingScheduleLaunch, StoreFailure>;
}
pub struct PendingScheduleLaunch {
    pub launch: Box<central_link_protocol::schedule_rpc::StartFreshSessionRun>,
    pub retain: Box<dyn FnOnce() + Send + Sync>,
}
