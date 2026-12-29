//! Composes the retained engine with the runtime's execution capabilities.
use crate::workspace_runtime::engine_admin_dispatch::{KIND_REGISTRY, finish_registered_discard};
use crate::workspace_runtime::engine_dispatch::{CoreTimedRows, WholeKind};
use crate::{WorkspaceRuntime, engine_admin_types::EngineKindName};
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_contracts::{
    AlarmNotPublished, CentralObservation, EngineSubject, EventCompletion, LegacyUnitOutcome,
    MailDeliveryReady, ObservedControl,
};
use fleet_engine::{
    AdminMachineKindRegistry, DiscardOutcome, EngineHost, FleetEngine, PreparedAttemptDiscard,
    WholeDueUnitControl, WholeUnitOutcome,
};
use fleet_runtime::DueBatchState;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};

impl<H: CentralStore, S: WorkspaceStores> EngineHost for WorkspaceRuntime<H, S> {
    type CentralStoreBackend = H;
    type TimedDueDispatch = CoreTimedRows;
    type WholeUnitKind = WholeKind;
    type AdminMachineKind = EngineKindName;
    fn due_batch_scope(&self) -> impl Send + '_ {
        self.live_changes.due_batch()
    }
    fn drain(&self) -> &fleet_engine::DueDrain {
        &self.drain
    }
    async fn yield_pass(&self) -> Result<(), StoreFailure> {
        #[cfg(feature = "test-support")]
        if self.execution.test_faults().take_due_host_yield_skip() {
            return Ok(());
        }
        (self.yield_pass)().await
    }
    fn publication_retry_owned(&self) -> bool {
        self.publication_retry_owned
    }
    async fn has_due_candidate(
        &self,
        now: EngineTime,
        earliest: i64,
    ) -> Result<bool, StoreFailure> {
        self.due_candidate_at(now, earliest).await
    }
    fn central_store(&self) -> &H {
        self.execution.statement_host()
    }
    fn current_engine_time(&self) -> Result<EngineTime, StoreFailure> {
        self.execution.now()
    }
    fn host_id_source(&self) -> &dyn fleet_runtime_ports::IdSource {
        self.execution.ids()
    }
    fn due_batch_state(&self) -> &DueBatchState {
        self.execution.due_batches()
    }
    fn emit_central_observation(&self, observation: CentralObservation) {
        self.execution.observe(observation);
    }
    fn offer_ready_mail(&self, delivery: MailDeliveryReady) {
        (self.mail_delivery_ready)(delivery);
    }
    fn direct_claim_retired(&self, machine: fleet_contracts::MailClaimRetired) {
        (self.mail_claim_retired)(machine);
    }
    async fn organization_is_provisioned(&self) -> Result<bool, StoreFailure> {
        self.alarm_organization_is_provisioned().await
    }
    fn timed_due_dispatch(&self) -> &CoreTimedRows {
        &CoreTimedRows
    }
    fn admin_machine_kind_registry(
        &self,
    ) -> &'static AdminMachineKindRegistry<'static, Self::AdminMachineKind> {
        &KIND_REGISTRY
    }
    async fn finish_registered_discard(
        &self,
        discard: PreparedAttemptDiscard<'_, Self>,
    ) -> Result<DiscardOutcome, StoreFailure> {
        finish_registered_discard(discard).await
    }
    fn ordered_whole_units(&self) -> &'static [WholeKind] {
        &[]
    }
    fn whole_unit(&self, kind: WholeKind) -> WholeDueUnitControl {
        match kind {}
    }
    async fn run_whole_unit(
        &self,
        kind: WholeKind,
        _now: EngineTime,
        _subject: &EngineSubject,
        _observed: &ObservedControl,
    ) -> Result<WholeUnitOutcome, LegacyUnitOutcome> {
        match kind {}
    }
    #[cfg(feature = "test-support")]
    fn engine_test_pause_points(&self) -> &fleet_runtime::PausePoints {
        self.execution.pause_points()
    }
    #[cfg(feature = "test-support")]
    fn record_engine_completion_entry(&self) {
        self.execution.record_engine_completion_entry();
    }
}

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    fn event_committed(&self) {
        #[cfg(feature = "test-support")]
        self.after_event_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.wake_revocation_feed();
        self.execution.record_completion_attempt();
    }

    pub(crate) async fn prepare_after_reply(&self) -> Option<fleet_engine::AfterReply> {
        self.event_committed();
        let work = FleetEngine::new(self).prepare_reply().await?;
        #[cfg(feature = "test-support")]
        let work = work.observed(self.execution.record_pending_reply_drain());
        Some(work)
    }

    pub async fn reply_accepted(&self, after: fleet_engine::AfterReply) {
        let engine = FleetEngine::new(self);
        #[cfg(feature = "test-support")]
        {
            let faults = self.execution.test_faults();
            if faults.take_deferred_due_work_drop() {
                return;
            }
            let _ = futures_util::future::select(
                std::pin::pin!(faults.reply_drain_cut()),
                std::pin::pin!(engine.reply_accepted(after)),
            )
            .await;
        }
        #[cfg(not(feature = "test-support"))]
        engine.reply_accepted(after).await;
    }

    pub async fn drive_fired_alarm(
        &self,
        alarm: fleet_engine::FiredAlarm,
    ) -> Result<EventCompletion, AlarmNotPublished> {
        self.event_committed();
        FleetEngine::new(self).alarm_fired(alarm).await
    }

    #[cfg(feature = "test-support")]
    pub async fn after_event(&self) -> Result<EventCompletion, AlarmNotPublished> {
        self.drive_fired_alarm(FleetEngine::new(self).fixture_alarm())
            .await
    }
}
