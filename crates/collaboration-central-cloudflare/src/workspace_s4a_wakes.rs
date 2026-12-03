//! Lend this Central object's transaction to Core's S4a wake work.
#[cfg(feature = "test-support")]
use super::AlarmPolicy;
use super::{CentralStatements, SendFuture, statement_store};
use central_storage::StoreFailure;
use collaboration_central_core::{
    ExpiredWakeMail, RejectedS4aDue, S4aDueWork, S4aWakeTransactions,
};
use fleet_engine::{CheckedDueFailure, CheckedDueUnit, FailureRecord};
use futures_util::future::BoxFuture;
use std::ops::ControlFlow;

impl S4aWakeTransactions for CentralStatements {
    fn apply_due(
        &self,
        work: S4aDueWork,
    ) -> BoxFuture<'_, Result<CheckedDueUnit<Box<RejectedS4aDue>>, CheckedDueFailure>> {
        Box::pin(SendFuture::new(async move {
            match statement_store::write_checked_due(&self.connection, async move |transaction| {
                work.apply(
                    &mut statement_store::WorkerExecutorLender::from_storage_executor(transaction),
                )
                .await
            })
            .await?
            {
                ControlFlow::Continue(applied) => Ok(applied),
                ControlFlow::Break(rollback) => rollback.after_rollback(),
            }
        }))
    }

    fn charge_rejected_due(
        &self,
        rejected: Box<RejectedS4aDue>,
        now: workspace_model::Timestamp,
    ) -> BoxFuture<'_, Result<Option<FailureRecord>, CheckedDueFailure>> {
        Box::pin(SendFuture::new(async move {
            match statement_store::write_checked_due(&self.connection, async move |transaction| {
                rejected
                    .charge(
                        &mut statement_store::WorkerExecutorLender::from_storage_executor(
                            transaction,
                        ),
                        now,
                    )
                    .await
            })
            .await?
            {
                ControlFlow::Continue(charged) => Ok(charged),
                ControlFlow::Break(failure) => Err(failure),
            }
        }))
    }

    fn settle_expired_mail(
        &self,
        work: ExpiredWakeMail,
    ) -> BoxFuture<'_, Result<(), StoreFailure>> {
        Box::pin(SendFuture::new(async move {
            match statement_store::write_checked_due(&self.connection, async move |transaction| {
                work.apply(
                    &mut statement_store::WorkerExecutorLender::from_storage_executor(transaction),
                )
                .await
            })
            .await
            .map_err(|_| StoreFailure::Unavailable)?
            {
                ControlFlow::Continue(()) => Ok(()),
                ControlFlow::Break(failure) => Err(failure),
            }
        }))
    }

    #[cfg(feature = "test-support")]
    fn execute_command(
        &self,
        command: collaboration_central_core::S4aWakeCommand,
    ) -> BoxFuture<'_, Result<workspace_model::s4a_wake_wire::WakeCommandReply, StoreFailure>> {
        Box::pin(SendFuture::new(async move {
            statement_store::write_direct_with_engine_alarm(
                &self.connection,
                AlarmPolicy::Engine(
                    self.state.storage(),
                    self.clock.clone(),
                    self.direct_write_decider(),
                ),
                async move |transaction| {
                    command
                        .apply(
                            &mut statement_store::WorkerExecutorLender::from_storage_executor(
                                transaction,
                            ),
                        )
                        .await
                },
            )
            .await
            .map_err(StoreFailure::from)
        }))
    }
}
