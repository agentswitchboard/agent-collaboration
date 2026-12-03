//! Due S4a wakes and delivery retries, each applied in its own host transaction under its own
//! attempt record, and the delivery step that follows an expired wake offer.
use crate::WorkspaceRuntime;
use crate::s4a_wake_composition::{ExpiredWakeMail, S4aDueKind, S4aDueWork};
use central_engine_model::{DueRow, EngineTime};
use fleet_contracts::EngineSubject;
use fleet_engine::FleetEngine;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use std::sync::atomic::{AtomicBool, Ordering};

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    /// Applies one due S4a row. Returns whether a wake fired an occurrence as a new delivery,
    /// and whether Central's store is down. A host that lends no S4a transactions cannot
    /// apply it.
    pub(super) async fn dispatch_due_s4a(
        &self,
        engine: &FleetEngine<'_, Self>,
        kind: S4aDueKind,
        row: DueRow,
    ) -> (bool, bool) {
        let (Some(transactions), Some(occurrence), Ok(now)) = (
            self.s4a_wakes.as_ref(),
            EngineTime::from_timestamp_millis(row.occurrence_ms),
            self.execution.now(),
        ) else {
            return (false, true);
        };
        let subject = EngineSubject {
            kind: kind.machine_kind(),
            key: row.key.clone(),
        };
        let work = S4aDueWork {
            kind,
            key: row.key,
            occurrence,
            now,
            ids: self.execution.shared_ids(),
        };
        let fired = AtomicBool::new(false);
        let (_, down) = engine
            .run_checked_due_machine_instance(
                &subject,
                async {
                    let applied = transactions.apply_due(work).await?;
                    fired.store(applied.fired, Ordering::Relaxed);
                    Ok(applied.unit)
                },
                |rejected, now| transactions.charge_rejected_due(rejected, now),
            )
            .await;
        (fired.load(Ordering::Relaxed), down)
    }

    /// Runs one S4a wake operation from an already proven caller through the host's loan and
    /// publishes the engine alarm, for fixtures that drive S4a wakes before their link
    /// operations exist.
    #[cfg(feature = "test-support")]
    pub async fn execute_s4a_wake_command(
        &self,
        command: workspace_model::s4a_wake_wire::WakeCommand,
    ) -> Result<workspace_model::s4a_wake_wire::WakeCommandReply, central_storage::StoreFailure>
    {
        let Some(transactions) = self.s4a_wakes.as_ref() else {
            return Err(central_storage::StoreFailure::Unavailable);
        };
        let now = self
            .execution
            .now()
            .map_err(|_| central_storage::StoreFailure::Unavailable)?;
        let _turn = self.execution.take_central_turn().await;
        transactions
            .execute_command(crate::s4a_wake_composition::S4aWakeCommand {
                caller: fleet_wakes::proven_caller(&command.caller),
                operation: command.operation,
                now,
                ids: self.execution.shared_ids(),
            })
            .await
    }

    /// After Central expired the offer `message_key`, the delivery in flight under it becomes
    /// uncertain. This step is idempotent; when it cannot run, the delivery's own due row at
    /// the offer's window end settles it, and a reconcile of the delivery does so before
    /// reading evidence, so the delivery never stays stuck.
    pub(super) async fn settle_expired_wake_offer(&self, message_key: &str) {
        let (Some(transactions), Ok(message_id), Ok(now)) = (
            self.s4a_wakes.as_ref(),
            message_key.parse(),
            self.execution.now(),
        ) else {
            return;
        };
        let _ = transactions
            .settle_expired_mail(ExpiredWakeMail {
                message_id,
                now,
                ids: self.execution.shared_ids(),
            })
            .await;
    }
}
