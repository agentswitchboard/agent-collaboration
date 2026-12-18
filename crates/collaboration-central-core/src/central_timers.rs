//! Organization gating and startup re-publication; the engine owns due work.
use crate::WorkspaceRuntime;
use central_engine_model::{
    DueBatchPolicy, DueEntry, DueListKind, DueRow, EngineTime, InstanceKey, Machine,
    RetirementThreshold,
};
use central_storage::{EngineAlarmPlan, StoreFailure};
use fleet_contracts::EngineSubject;
use fleet_engine::{FleetEngine, SourceDiscovery, read_due_entries, timed_source_attempt_subject};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_wakes::{WakeStore, WakeTimer};

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "central_timers_test.rs"]
mod tests;

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use tests::{HeldTime, OutsideWakeDispatch};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(crate) fn wake_attempt_subject(key: InstanceKey) -> EngineSubject {
        EngineSubject {
            kind: WakeTimer::KIND,
            key,
        }
    }

    pub(crate) async fn alarm_organization_is_provisioned(&self) -> Result<bool, StoreFailure> {
        match crate::prepare_central_alarm(
            self.execution.statement_host(),
            self.stamp_store.as_ref(),
        )
        .await?
        {
            crate::CentralOrganizationIdentity::Unprovisioned => Ok(false),
            crate::CentralOrganizationIdentity::Stamped { organization_id }
                if &organization_id == self.execution.organization() =>
            {
                Ok(true)
            }
            crate::CentralOrganizationIdentity::Stamped { .. } => {
                Err(corrupt("signin_organization_identity.id"))
            }
        }
    }
    pub(crate) async fn dispatch_due_wake(
        &self,
        engine: &FleetEngine<'_, Self>,
        row: DueRow,
    ) -> (bool, bool) {
        engine
            .run_due_machine_instance::<WakeTimer, _>(
                &WakeStore::new(self, fleet_mail::plan_queued_system_message),
                row,
                "automation_wakes.due_at",
                |occurrence| fleet_wakes::Event::Due { occurrence },
            )
            .await
    }

    pub(crate) async fn fire_committed_overdue_wake(
        &self,
        wake_id: &workspace_ids::WakeId,
        due_at: EngineTime,
    ) -> Result<(), StoreFailure> {
        if self.execution.now()? < due_at || !self.alarm_organization_is_provisioned().await? {
            return Ok(());
        }
        let now = self.execution.now()?;
        if now >= due_at {
            let row = DueRow {
                key: InstanceKey(wake_id.to_string()),
                occurrence_ms: due_at.timestamp_millis(),
                effective_due_ms: due_at.timestamp_millis(),
            };
            self.dispatch_overdue_wake(&FleetEngine::new(self), now, row)
                .await;
        }
        Ok(())
    }

    /// Recover due accepted wakes on a cold open that is not itself an alarm drive.
    pub async fn recover_cold_alarm(&self) -> Result<(), StoreFailure> {
        if !self.alarm_organization_is_provisioned().await? {
            return self.publish_alarm_plan(EngineAlarmPlan::Clear).await;
        }
        let now = self.execution.now()?;
        let engine = FleetEngine::new(self);
        let source = timed_source_attempt_subject(WakeTimer::KIND);
        let discover = read_due_entries(
            self.execution.statement_host(),
            DueListKind::Wakes,
            now,
            DueBatchPolicy::DEFAULT.per_kind_cap,
        );
        match engine
            .run_source_controlled_discovery(&source, discover)
            .await
        {
            SourceDiscovery::Discovered(entries) => {
                self.dispatch_overdue_wake_entries(&engine, now, entries)
                    .await;
            }
            SourceDiscovery::Skipped => {}
            SourceDiscovery::StoreDown(failure) => return Err(failure),
        }
        self.publish_alarm_plan(EngineAlarmPlan::Recompute).await
    }

    async fn dispatch_overdue_wake(
        &self,
        engine: &FleetEngine<'_, Self>,
        _started_at: EngineTime,
        row: DueRow,
    ) -> bool {
        #[cfg(feature = "test-support")]
        self.record_wake_start(_started_at, &row.key);
        self.dispatch_due_wake(engine, row).await.1
    }

    async fn dispatch_overdue_wake_entries(
        &self,
        engine: &FleetEngine<'_, Self>,
        now: EngineTime,
        entries: Vec<DueEntry>,
    ) {
        for entry in entries {
            let central_down = match entry {
                DueEntry::Due(row) => self.dispatch_overdue_wake(engine, now, row).await,
                DueEntry::Unreadable { key, reason } => {
                    #[cfg(feature = "test-support")]
                    self.record_wake_start(now, &key);
                    let subject = Self::wake_attempt_subject(key);
                    engine
                        .fail_unreadable_subject(&subject, RetirementThreshold::DEFAULT, reason)
                        .await
                }
                // Without a key there is no wake to charge. Holding the source
                // would also suppress every healthy wake in this organization.
                DueEntry::UnreadableSubject { .. } => continue,
            };
            if central_down {
                break;
            }
        }
    }

    #[cfg(feature = "test-support")]
    fn record_wake_start(&self, started_at: EngineTime, key: &InstanceKey) {
        self.execution
            .due_batches()
            .record_unit_start(fleet_runtime::DueUnitStart {
                batch_start_unix_millis: started_at.timestamp_millis(),
                machine_kind: WakeTimer::KIND.0.to_owned(),
                subject_key: key.0.clone(),
            });
    }

    pub async fn recompute_alarm(&self) -> Result<(), StoreFailure> {
        let plan = if self.alarm_organization_is_provisioned().await? {
            EngineAlarmPlan::Recompute
        } else {
            EngineAlarmPlan::Clear
        };
        self.publish_alarm_plan(plan).await
    }

    async fn publish_alarm_plan(&self, plan: EngineAlarmPlan) -> Result<(), StoreFailure> {
        FleetEngine::new(self)
            .publish_engine_alarm(plan)
            .await
            .map(|_| ())
            .map_err(|error| error.failure)
    }
}
