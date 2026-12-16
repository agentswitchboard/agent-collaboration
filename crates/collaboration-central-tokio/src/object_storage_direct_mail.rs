//! Lend the stock SQLite transaction to the portable direct-message owner.
use super::{
    AlarmPublication, AlarmPublicationFailure, AlarmPublicationStatus, FleetTime,
    NativeTransaction, ObjectStorage, StoreFailure,
};
use collaboration_central_core::{
    ExpiredWakeMail, RejectedS4aDue, S4aDueApplied, S4aDueWork, S4aWakeTransactions,
};
use fleet_engine::{CheckedDueFailure, FailureRecord};
use fleet_mail::{
    AdmittedDirectSend, AppliedDirectStatus, ApplyMark, ApplyReceiptBatch, DirectMark,
    DirectMessageStore, DirectOffer, DirectOfferLookup, DirectReadFailure, DirectSendLookup,
    DirectSendResult, DirectWriteFailure, OfferPageLookup, OwnedDirectStatus, RejectedDirectMark,
    RestoredMailReceiptBatch, RetainedDirectSendRead, direct_mark_apply, direct_status_apply,
    direct_store_reads,
    direct_store_writes::{self, DirectApplyFailure, DirectWriteOutcome},
};
use fleet_runtime_ports::{Clock, IdSource};
use futures_util::future::BoxFuture;
use std::{ops::ControlFlow, sync::Arc};

macro_rules! native_read {
    ($name:ident, $command:ty, $answer:ty) => {
        fn $name(&self, command: $command) -> BoxFuture<'_, Result<$answer, DirectReadFailure>> {
            Box::pin(async move {
                let mut connection = self
                    .storage
                    .workspace_pool()
                    .await
                    .map_err(DirectReadFailure::from_store)?
                    .acquire()
                    .await
                    .map_err(|_| DirectReadFailure::Unavailable)?;
                direct_store_reads::$name(&mut NativeTransaction(&mut connection), command).await
            })
        }
    };
}

macro_rules! native_write {
    ($owner:ident, $name:ident, $command:ty, $answer:ty) => {
        fn $name(&self, command: $command) -> BoxFuture<'_, Result<$answer, DirectWriteFailure>> {
            Box::pin(async move {
                self.storage
                    .write_direct_with_engine_alarm(async move |connection| {
                        $owner::$name(&mut NativeTransaction(connection), command).await
                    })
                    .await
            })
        }
    };
}

/// The native direct-message port owns the applying clock for receipts.
pub struct NativeDirectMessageStore {
    storage: Arc<ObjectStorage>,
    clock: Arc<dyn Clock>,
}

impl NativeDirectMessageStore {
    #[must_use]
    pub fn new(storage: Arc<ObjectStorage>, clock: Arc<dyn Clock>) -> Self {
        Self { storage, clock }
    }
}

impl DirectMessageStore for NativeDirectMessageStore {
    native_read!(read_retained_send, DirectSendLookup, RetainedDirectSendRead);
    native_read!(read_offer_page, OfferPageLookup, fleet_mail::OfferPageRead);
    native_read!(read_offer, DirectOfferLookup, Option<DirectOffer>);

    native_write!(
        direct_store_writes,
        apply_direct_send,
        AdmittedDirectSend,
        DirectSendResult
    );
    fn apply_receipt_batch(
        &self,
        receipt: RestoredMailReceiptBatch,
        ids: Arc<dyn IdSource>,
    ) -> BoxFuture<'_, Result<ApplyReceiptBatch, DirectWriteFailure>> {
        Box::pin(async move {
            self.storage
                .write_direct_with_engine_alarm(async move |connection| {
                    #[cfg(feature = "test-support")]
                    let mut transaction = super::receipt_witness::NativeReceiptTransaction::new(
                        connection,
                        &self.storage.receipt_enrollment_read,
                    );
                    #[cfg(not(feature = "test-support"))]
                    let mut transaction = NativeTransaction(connection);
                    #[cfg(feature = "test-support")]
                    if self
                        .storage
                        .receipt_enrollment_read
                        .fail_after_first
                        .swap(false, std::sync::atomic::Ordering::Relaxed)
                    {
                        return collaboration_central_core::fail_receipt_batch_after_first_step(
                            &mut transaction,
                            receipt,
                            self.clock.as_ref(),
                            ids.as_ref(),
                        )
                        .await;
                    }
                    collaboration_central_core::apply_receipt_batch_with_wakes(
                        &mut transaction,
                        receipt,
                        self.clock.as_ref(),
                        ids.as_ref(),
                    )
                    .await
                })
                .await
        })
    }
    native_write!(
        direct_status_apply,
        settle_and_read_status,
        OwnedDirectStatus,
        AppliedDirectStatus
    );
    fn apply_mark(
        &self,
        command: DirectMark,
    ) -> BoxFuture<'_, Result<ApplyMark, CheckedDueFailure>> {
        Box::pin(async move {
            #[cfg(feature = "test-support")]
            let lose_answer_after_commit = match self
                .storage
                .faults
                .take_direct_mark_answer_loss(&command.message_id)
            {
                Some(fleet_runtime::DirectMarkAnswerLoss::BeforeApplying) => {
                    return Err(CheckedDueFailure::AnswerLost);
                }
                Some(fleet_runtime::DirectMarkAnswerLoss::AfterCommit) => true,
                None => false,
            };
            match self
                .storage
                .write_checked_due(async move |connection| {
                    direct_mark_apply::apply_mark(&mut NativeTransaction(connection), command).await
                })
                .await?
            {
                ControlFlow::Continue(applied) => {
                    #[cfg(feature = "test-support")]
                    if lose_answer_after_commit {
                        return Err(CheckedDueFailure::AnswerLost);
                    }
                    Ok(applied)
                }
                ControlFlow::Break(rollback) => rollback.after_rollback(),
            }
        })
    }

    fn charge_rejected_mark(
        &self,
        rejection: Box<RejectedDirectMark>,
        now: workspace_model::Timestamp,
    ) -> BoxFuture<'_, Result<Option<FailureRecord>, CheckedDueFailure>> {
        Box::pin(async move {
            match self
                .storage
                .write_checked_due(async move |connection| {
                    direct_mark_apply::charge_rejected_mark(
                        &mut NativeTransaction(connection),
                        *rejection,
                        now,
                    )
                    .await
                })
                .await?
            {
                ControlFlow::Continue(charged) => Ok(charged),
                ControlFlow::Break(failure) => Err(failure),
            }
        })
    }
}

/// Whether this process holds a live link to an organization's Router.
pub(crate) type MachineLinkProbe = Arc<dyn Fn(&workspace_ids::MachineId) -> bool + Send + Sync>;

/// Lends the stock SQLite transaction to Core's S4a wake work.
pub struct NativeS4aWakeTransactions {
    storage: Arc<ObjectStorage>,
    connected: MachineLinkProbe,
}

impl NativeS4aWakeTransactions {
    #[must_use]
    pub(crate) fn new(storage: Arc<ObjectStorage>, connected: MachineLinkProbe) -> Self {
        Self { storage, connected }
    }
}

impl S4aWakeTransactions for NativeS4aWakeTransactions {
    fn apply_due(
        &self,
        work: S4aDueWork,
    ) -> BoxFuture<'_, Result<S4aDueApplied, CheckedDueFailure>> {
        Box::pin(async move {
            let connected = |machine: &workspace_ids::MachineId| self.is_machine_connected(machine);
            match self
                .storage
                .write_checked_due(async move |connection| {
                    work.apply(&mut NativeTransaction(connection), &connected)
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
        rejected: Box<RejectedS4aDue>,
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

    fn settle_expired_mail(
        &self,
        work: ExpiredWakeMail,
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

    fn is_machine_connected(&self, machine_id: &workspace_ids::MachineId) -> bool {
        (self.connected)(machine_id)
    }

    #[cfg(feature = "test-support")]
    fn execute_command(
        &self,
        command: collaboration_central_core::S4aWakeCommand,
    ) -> BoxFuture<'_, Result<workspace_model::s4a_wake_wire::WakeCommandReply, StoreFailure>> {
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

impl ObjectStorage {
    pub(super) async fn write_checked_due<Answer, Rejected>(
        &self,
        apply: impl AsyncFnOnce(&mut sqlx::SqliteConnection) -> Result<Answer, Rejected>,
    ) -> Result<ControlFlow<Rejected, Answer>, CheckedDueFailure> {
        let _order = self.lock_batch_order().await;
        self.opened()
            .await
            .map_err(CheckedDueFailure::from_store)?
            .run_transaction(async move |connection| {
                Ok(match apply(connection).await {
                    Ok(answer) => ControlFlow::Continue(answer),
                    Err(rollback) => ControlFlow::Break(rollback),
                })
            })
            .await
            .map_err(CheckedDueFailure::from_store)
    }

    pub(super) async fn write_direct_with_engine_alarm<Answer>(
        &self,
        apply: impl AsyncFnOnce(
            &mut sqlx::SqliteConnection,
        ) -> Result<DirectWriteOutcome<Answer>, DirectApplyFailure>,
    ) -> Result<Answer, DirectWriteFailure> {
        let _order = self.lock_batch_order().await;
        let store = self
            .opened()
            .await
            .map_err(DirectWriteFailure::from_store)?;
        let settled = store
            .run_transaction(async move |connection| {
                let applied = match apply(connection).await {
                    Ok(applied) => applied,
                    Err(failure) => return Ok(ControlFlow::Break(failure)),
                };
                let alarm = if applied.alarm.is_some() {
                    if self.engine_publication.is_none() {
                        return Err(StoreFailure::AlarmUnpublishable {
                            reason: AlarmPublicationFailure::ClockUnavailable,
                        });
                    }
                    Some(Self::read_engine_inputs(connection).await?)
                } else {
                    None
                };
                Ok(ControlFlow::Continue((applied.outcome, alarm)))
            })
            .await
            .map_err(DirectWriteFailure::from_store)?;

        let (outcome, alarm) = match settled {
            ControlFlow::Break(error) => return Err(error.into_write_failure()),
            ControlFlow::Continue(committed) => committed,
        };
        if let (Some(alarm), Some(engine)) = (alarm, self.engine_publication.as_ref()) {
            #[cfg(feature = "test-support")]
            self.central_publication_pauses
                .reached_central(fleet_runtime::PausePoint::AfterStoreApplied)
                .await;
            let published = self.publish_engine_alarm(
                alarm.earliest_on_grid_due_unix_millis,
                alarm.earliest_legacy_due_unix_millis,
            );
            let status = match published {
                AlarmPublication::Set { .. } | AlarmPublication::Cleared => {
                    AlarmPublicationStatus::Published {
                        deadline: self
                            .alarm
                            .borrow()
                            .map(|at| FleetTime::from_unix_millis(at.unix_millis())),
                    }
                }
                AlarmPublication::Failed { .. } | AlarmPublication::Unchanged => {
                    AlarmPublicationStatus::Failed {
                        at: engine.clock.now(),
                    }
                }
            };
            self.publication_status.send_replace(status);
        }
        Ok(outcome)
    }
}
