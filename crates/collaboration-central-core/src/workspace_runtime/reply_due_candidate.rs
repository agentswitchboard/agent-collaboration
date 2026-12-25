//! Check eligibility before handing a reply to a writer, without running a unit.
use crate::WorkspaceRuntime;
use central_engine_model::{DueListKind, EngineTime, MachineKind};
use fleet_engine::FleetEngine;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    pub(crate) async fn due_candidate_at(
        &self,
        now: EngineTime,
        earliest: i64,
    ) -> Result<bool, central_storage::StoreFailure> {
        if earliest <= now.timestamp_millis() {
            return Ok(true);
        }
        let store = self.execution.statement_host();
        let horizon = now
            .checked_add_signed(central_engine_model::DueBatchPolicy::DEFAULT.look_ahead)
            .filter(|at| central_engine_model::supported_time(*at))
            .unwrap_or(now);
        // Only timers use look-ahead. A future window or drain cannot by itself
        // cause a pass. Approval deadlines also observe the durable time floor.
        if earliest <= horizon.timestamp_millis() {
            let timers = [
                DueListKind::Wakes,
                DueListKind::Schedules,
                #[cfg(feature = "test-support")]
                DueListKind::Probes,
            ]
            .map(|kind| MachineKind(kind.machine_kind()));
            if FleetEngine::new(self)
                .look_ahead_timer_is_runnable(&timers, now, horizon)
                .await?
            {
                return Ok(true);
            }
        }
        let cutoff = approval_due_cutoff(store, self.execution.organization(), now).await?;
        if earliest > cutoff.timestamp_millis() {
            return Ok(false);
        }
        let query = central_engine_model::due_list_query(DueListKind::ApprovalExpiries, cutoff, 1)
            .map_err(|_| central_storage::StoreFailure::Unavailable)?;
        Ok(!store.read_timed_due_entries(query).await?.is_empty())
    }
}

pub(super) async fn approval_due_cutoff(
    store: &impl CentralStore,
    organization: &fleet_identity_protocol::OrganizationId,
    batch_start: EngineTime,
) -> Result<EngineTime, central_storage::StoreFailure> {
    let result = store
        .read(fleet_engine::approval_time_floor_statement(
            organization.as_str(),
        ))
        .await?;
    Ok(fleet_engine::decode_approval_time_floor(&result)?
        .map_or(batch_start, |observed| batch_start.max(observed)))
}
