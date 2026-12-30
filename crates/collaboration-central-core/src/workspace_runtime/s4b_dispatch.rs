#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Commits each due schedule step before sending the selected run start.

use central_engine_model::{DueRow, EngineTime};
use central_link_protocol::schedule_rpc::StartScheduleRunAdmission;
use fleet_contracts::EngineSubject;
use fleet_engine::FleetEngine;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_schedules::{StartDispatchFailure, StartFailureReason};

use crate::WorkspaceRuntime;
use crate::s4b_schedule_composition::{FailedScheduleStart, S4bDueKind, S4bDueWork, wire_start};

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    pub async fn trigger_reconnect_catch_up(
        &self,
        machine: &workspace_ids::MachineId,
    ) -> Result<(), central_storage::StoreFailure> {
        let Some(transactions) = self.s4b_schedules.as_ref() else {
            return Ok(());
        };
        let _turn = self.execution.take_central_turn().await;
        transactions
            .reconnect(crate::ReconnectSchedules {
                machine: machine.clone(),
                clock: self.execution.shared_clock(),
                ids: self.execution.shared_ids(),
            })
            .await
    }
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
        let mut launch = None;
        let mut dispatched_attachment = None;
        let (_, down) = engine
            .run_checked_due_machine_instance(
                &subject,
                async {
                    let applied = transactions.apply_due(work).await?;
                    recorded_run = applied.recorded_run;
                    start = applied.start;
                    launch = applied.launch;
                    dispatched_attachment = applied.dispatched_attachment;
                    Ok(applied.unit)
                },
                |rejected, _| transactions.charge_rejected_due(rejected),
            )
            .await;
        let Some(start) = start else {
            return (recorded_run, down);
        };
        let send = match wire_start(&start) {
            Ok(mut request) => {
                request.fresh_launch = launch.as_ref().map(|pending| pending.launch.clone());
                transactions
                    .dispatch_run_start(self.execution.organization().clone(), request)
                    .await
            }
            Err(_) => return (recorded_run, true),
        };
        // A recovery may have reached the Mac on an earlier send. Only a proved
        // non-send of the first offer authorizes retrying across a move, while a
        // Mac-originated CapacityFull reply must pass the current-attachment
        // check inside the settlement transaction. Only Macs up to 0.1.256 still send it, and
        // "busy" is the nearest reason such a Mac can read back.
        if let Some(pending) = launch
            && !matches!(
                send,
                Ok(StartScheduleRunAdmission::CapacityFull)
                    | Err(fleet_rpc::ScheduleCallFailure::CentralBusy
                        | fleet_rpc::ScheduleCallFailure::UnsupportedVocabulary
                        | fleet_rpc::ScheduleCallFailure::Transport(
                            fleet_rpc::CallFailure::NeverReached
                        ))
            )
        {
            (pending.retain)();
        }
        let rejection = match send {
            Err(fleet_rpc::ScheduleCallFailure::UnsupportedVocabulary) if !start.recovery => {
                Some(StartDispatchFailure::UnsentFirstOffer {
                    reason: StartFailureReason::InternalFault,
                    dispatched_attachment,
                })
            }
            Ok(StartScheduleRunAdmission::CapacityFull) => {
                dispatched_attachment.map(|replied_attachment| {
                    StartDispatchFailure::MacAdmissionRefused {
                        reason: StartFailureReason::SessionBusy,
                        replied_attachment,
                    }
                })
            }
            Err(fleet_rpc::ScheduleCallFailure::CentralBusy) if !start.recovery => {
                Some(StartDispatchFailure::UnsentFirstOffer {
                    reason: StartFailureReason::CentralBusy,
                    dispatched_attachment,
                })
            }
            Err(fleet_rpc::ScheduleCallFailure::Transport(
                fleet_rpc::CallFailure::NeverReached,
            )) if !start.recovery => Some(StartDispatchFailure::UnsentFirstOffer {
                reason: StartFailureReason::MacOffline,
                dispatched_attachment,
            }),
            Ok(StartScheduleRunAdmission::Accepted)
            | Err(
                fleet_rpc::ScheduleCallFailure::CentralBusy
                | fleet_rpc::ScheduleCallFailure::UnsupportedVocabulary
                | fleet_rpc::ScheduleCallFailure::Transport(_),
            ) => None,
        };
        if let Some(failure) = rejection {
            let failed = FailedScheduleStart {
                run_id: start.run_id,
                attempt: start.attempt,
                failure,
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

    /// Re-verifies inside the socket first-write organization turn that a queued
    /// `StartScheduleRun` still matches the persisted `Starting` run, attempt,
    /// saved attachment, and live session route before any bytes hit the wire.
    pub async fn schedule_start_is_owed_in_held_turn(
        &self,
        attachment: &fleet_contracts::MachineConnectionAttachment,
        start: &central_link_protocol::schedule_rpc::StartScheduleRun,
    ) -> Result<bool, central_storage::StoreFailure> {
        let Some(transactions) = self.s4b_schedules.as_ref() else {
            return Ok(false);
        };
        if &start.machine_id != attachment.machine_id() {
            return Ok(false);
        }
        let Ok(run_id) = start.run_id.as_str().to_owned().try_into() else {
            return Ok(false);
        };
        let Ok(attempt) = start.attempt.get().try_into() else {
            return Ok(false);
        };
        transactions
            .schedule_start_is_owed(crate::ScheduleStartWriteCheck {
                run_id,
                attempt,
                machine_id: attachment.machine_id().clone(),
                enrollment_id: attachment.enrollment_id().clone(),
                session_id: start.session_id.clone(),
            })
            .await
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
