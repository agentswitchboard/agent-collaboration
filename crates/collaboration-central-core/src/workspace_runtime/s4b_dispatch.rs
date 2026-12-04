#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Commits each due schedule step before sending the selected run start.

use central_engine_model::{DueRow, EngineTime};
use central_link_protocol::schedule_rpc::StartScheduleRunAdmission;
use fleet_contracts::EngineSubject;
use fleet_engine::FleetEngine;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_schedules::StartFailureReason;

use crate::WorkspaceRuntime;
use crate::s4b_schedule_composition::{FailedScheduleStart, S4bDueKind, S4bDueWork, wire_start};

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    pub(super) async fn dispatch_due_s4b(
        &self,
        engine: &FleetEngine<'_, Self>,
        kind: S4bDueKind,
        row: DueRow,
    ) -> (bool, bool) {
        let (Some(transactions), Some(occurrence)) = (
            self.s4b_schedules.as_ref(),
            EngineTime::from_timestamp_millis(row.occurrence_ms),
        ) else {
            return (false, true);
        };
        let subject = EngineSubject {
            kind: kind.machine_kind(),
            key: row.key.clone(),
        };
        let clock = self.execution.shared_clock();
        let ids = self.execution.shared_ids();
        let work = S4bDueWork {
            kind,
            key: row.key,
            occurrence,
            clock: clock.clone(),
            ids: ids.clone(),
        };
        let mut recorded_run = false;
        let mut start = None;
        let (_, down) = engine
            .run_checked_due_machine_instance(
                &subject,
                async {
                    let applied = transactions.apply_due(work).await?;
                    recorded_run = applied.recorded_run;
                    start = applied.start;
                    Ok(applied.unit)
                },
                |rejected, _| transactions.charge_rejected_due(rejected),
            )
            .await;
        let Some(start) = start else {
            return (recorded_run, down);
        };
        let send = match wire_start(&start) {
            Ok(request) => {
                transactions
                    .dispatch_run_start(self.execution.organization().clone(), request)
                    .await
            }
            Err(_) => Err(fleet_rpc::CallFailure::NeverReached),
        };
        // A recovery may have reached the Mac on an earlier send. Only a proved
        // non-send of the first offer authorizes a different attempt.
        let rejection = match send {
            Ok(StartScheduleRunAdmission::CapacityFull) => Some(StartFailureReason::SessionBusy),
            Err(fleet_rpc::CallFailure::NeverReached) if !start.recovery => {
                Some(StartFailureReason::MacOffline)
            }
            Ok(StartScheduleRunAdmission::Accepted)
            | Err(fleet_rpc::CallFailure::NeverReached | fleet_rpc::CallFailure::AnswerLost) => {
                None
            }
        };
        if let Some(reason) = rejection {
            let failed = FailedScheduleStart {
                run_id: start.run_id,
                attempt: start.attempt,
                reason,
                clock,
                ids,
            };
            if transactions
                .record_start_dispatch_failed(failed)
                .await
                .is_err()
            {
                return (recorded_run, true);
            }
        }
        (recorded_run, down)
    }

    #[cfg(feature = "test-support")]
    pub async fn execute_s4b_schedule_command(
        &self,
        command: workspace_model::s4b_schedule_wire::ScheduleCommand,
    ) -> Result<
        workspace_model::s4b_schedule_wire::ScheduleCommandReply,
        central_storage::StoreFailure,
    > {
        let Some(transactions) = self.s4b_schedules.as_ref() else {
            return Err(central_storage::StoreFailure::Unavailable);
        };
        let _turn = self.execution.take_central_turn().await;
        transactions
            .execute_command(crate::S4bScheduleCommand {
                command,
                clock: self.execution.shared_clock(),
                ids: self.execution.shared_ids(),
            })
            .await
    }
}
