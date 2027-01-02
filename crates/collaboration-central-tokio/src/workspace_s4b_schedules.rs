#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Tokio's transaction loan and live machine-link transport for schedules.

use central_link_protocol::{
    FreshCorrelationId, MacCall, MacCallAddress, MacCallReply, TypedCallResult,
    schedule_rpc::{
        StartScheduleRun, StartScheduleRunAdmission, expect_start_schedule_run_receipt,
        start_schedule_run_envelope,
    },
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    FailedScheduleStart, RejectedS4bDue, S4bDueApplied, S4bDueWork, S4bScheduleTransactions,
    ScheduleStartWriteCheck, TYPED_LINK_CALL_TIMEOUT,
};
use fleet_engine::{CheckedDueFailure, FailureRecord};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::CallFailure;
use futures_util::future::BoxFuture;
use router_clock::RuntimeClock;
use std::{ops::ControlFlow, sync::Arc};

use super::{NativeTransaction, ObjectStorage};
use crate::machine_push_registry::MachinePushRegistry;

pub(crate) struct NativeScheduleTransactions {
    pub(crate) grants: central_link_call_composition::ScheduleGrants,
    pub(crate) storage: Arc<ObjectStorage>,
    pub(crate) registry: MachinePushRegistry,
    pub(crate) organization: OrganizationId,
    pub(crate) clock: Arc<dyn RuntimeClock>,
}

impl S4bScheduleTransactions for NativeScheduleTransactions {
    fn reconnect(
        &self,
        command: collaboration_central_core::ReconnectSchedules,
    ) -> BoxFuture<'_, Result<(), StoreFailure>> {
        Box::pin(async move {
            self.storage
                .write_direct_with_engine_alarm(async move |connection| {
                    command.apply(&mut NativeTransaction(connection)).await
                })
                .await
                .map_err(StoreFailure::from)
        })
    }
    fn apply_due(
        &self,
        work: S4bDueWork,
    ) -> BoxFuture<'_, Result<S4bDueApplied, CheckedDueFailure>> {
        Box::pin(async move {
            let connected = |machine: &workspace_ids::MachineId| {
                self.is_machine_connected_for_schedules(machine)
            };
            match self
                .storage
                .write_checked_due(async move |connection| {
                    work.apply(&mut NativeTransaction(connection), &connected, &self.grants)
                        .await
                })
                .await?
            {
                ControlFlow::Continue(applied) => Ok(applied),
                ControlFlow::Break(rollback) => rollback.after_rollback(),
            }
        })
    }

    fn charge_rejected_due(
        &self,
        rejected: Box<RejectedS4bDue>,
    ) -> BoxFuture<'_, Result<Option<FailureRecord>, CheckedDueFailure>> {
        Box::pin(async move {
            match self
                .storage
                .write_checked_due(async move |connection| {
                    rejected.charge(&mut NativeTransaction(connection)).await
                })
                .await?
            {
                ControlFlow::Continue(charged) => Ok(charged),
                ControlFlow::Break(failure) => Err(failure),
            }
        })
    }

    fn dispatch_run_start(
        &self,
        organization: OrganizationId,
        start: StartScheduleRun,
    ) -> BoxFuture<'_, Result<StartScheduleRunAdmission, fleet_rpc::ScheduleCallFailure>> {
        Box::pin(async move {
            let expectation = expect_start_schedule_run_receipt(organization.clone(), &start);
            let request =
                MacCall::StartScheduleRun(start_schedule_run_envelope(organization.clone(), start));
            let address = MacCallAddress::from(&request);
            let deadline = self.clock.monotonic_now().after(TYPED_LINK_CALL_TIMEOUT);
            let correlation = FreshCorrelationId::mint_at(self.clock.now().unix_millis());
            let pending = self.registry.queue_schedule_call(
                &organization,
                correlation,
                request,
                address,
                deadline,
            )?;
            match pending.wait(self.clock.as_ref()).await? {
                TypedCallResult::Answered {
                    reply: MacCallReply::StartScheduleRun(reply),
                } => expectation
                    .check_reply(reply)
                    .map(|receipt| receipt.admission)
                    .map_err(|_| {
                        fleet_rpc::ScheduleCallFailure::Transport(CallFailure::AnswerLost)
                    }),
                TypedCallResult::Answered { .. } | TypedCallResult::Refused { .. } => Err(
                    fleet_rpc::ScheduleCallFailure::Transport(CallFailure::AnswerLost),
                ),
            }
        })
    }

    fn record_start_dispatch_failed(
        &self,
        work: FailedScheduleStart,
    ) -> BoxFuture<'_, Result<(), StoreFailure>> {
        Box::pin(async move {
            match self
                .storage
                .write_checked_due(async move |connection| {
                    work.apply(&mut NativeTransaction(connection)).await
                })
                .await
                .map_err(|_| StoreFailure::Unavailable)?
            {
                ControlFlow::Continue(()) => Ok(()),
                ControlFlow::Break(failure) => Err(failure),
            }
        })
    }

    fn schedule_start_is_owed(
        &self,
        check: ScheduleStartWriteCheck,
    ) -> BoxFuture<'_, Result<bool, StoreFailure>> {
        Box::pin(async move {
            let _order = self.storage.lock_batch_order().await;
            let outcome = self
                .storage
                .opened()
                .await?
                .run_transaction(async move |connection| {
                    let owed = check.check(&mut NativeTransaction(connection)).await?;
                    Ok::<_, StoreFailure>(ControlFlow::Continue(owed))
                })
                .await?;
            match outcome {
                ControlFlow::Continue(owed) => Ok(owed),
                ControlFlow::Break(()) => Ok(false),
            }
        })
    }

    fn is_machine_connected_for_schedules(&self, machine_id: &workspace_ids::MachineId) -> bool {
        self.registry
            .supports_schedule_start(&self.organization, machine_id)
    }

    #[cfg(feature = "test-support")]
    fn execute_command(
        &self,
        command: collaboration_central_core::S4bScheduleCommand,
    ) -> BoxFuture<'_, Result<workspace_model::s4b_schedule_wire::ScheduleCommandReply, StoreFailure>>
    {
        Box::pin(async move {
            self.storage
                .write_direct_with_engine_alarm(async move |connection| {
                    command.apply(&mut NativeTransaction(connection)).await
                })
                .await
                .map_err(StoreFailure::from)
        })
    }
}

#[cfg(test)]
#[path = "workspace_s4b_schedules_test.rs"]
mod tests;
