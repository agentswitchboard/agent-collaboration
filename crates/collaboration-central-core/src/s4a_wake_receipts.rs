//! A Router's receipt on a wake mail message advances the S4a delivery that handed it off, in
//! the receipt's own transaction. Inbox custody re-arms nothing: the delivery stays in flight
//! with no window left to wait on. A refusal of a message the Router already holds settles it
//! only when a delivery's hand-off still waits on that message; a timer wake keeps the mail
//! owner's answer that it was already settled.
use super::EngineIds;
use central_engine_model::{Context, EngineTime};
use central_storage::EngineAlarmPlan;
use fleet_lent_transaction::CentralTransaction;
use fleet_mail::direct_store_writes::{DirectApplyFailure, DirectWriteOutcome};
use fleet_mail::{
    ApplyReceiptBatch, RestoredMailReceiptBatch, SettledReceiptItem, SettledReceiptOutcome,
    SettledWakeOutcome, refuse_held_wake,
};
use fleet_runtime_ports::{Clock, IdSource};
use fleet_wakes::{S4aWakeService, WakeMailOutcome, WakeMailSettlement};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
#[cfg(feature = "test-support")]
use std::sync::Arc;
use workspace_ids::MessageId;
use workspace_model::central_mail::ReceiptResult;

/// Settle each wake before a later receipt can observe its message.
pub async fn apply_receipt_batch_with_wakes<T: CentralTransaction>(
    transaction: &mut T,
    batch: RestoredMailReceiptBatch,
    clock: &dyn Clock,
    ids: &dyn IdSource,
) -> Result<DirectWriteOutcome<ApplyReceiptBatch>, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    settle_batch(transaction, batch, clock, ids, || Ok(())).await
}

#[cfg(feature = "test-support")]
pub async fn fail_receipt_batch_after_first_step<T: CentralTransaction>(
    transaction: &mut T,
    batch: RestoredMailReceiptBatch,
    clock: &dyn Clock,
    ids: &dyn IdSource,
) -> Result<DirectWriteOutcome<ApplyReceiptBatch>, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    settle_batch(transaction, batch, clock, ids, || {
        Err(central_storage::StoreFailure::Unavailable.into())
    })
    .await
}

async fn settle_batch<T: CentralTransaction>(
    transaction: &mut T,
    batch: RestoredMailReceiptBatch,
    clock: &dyn Clock,
    ids: &dyn IdSource,
    after_step: impl Fn() -> Result<(), DirectApplyFailure> + Send,
) -> Result<DirectWriteOutcome<ApplyReceiptBatch>, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let mut admitted = match batch.admit(transaction, clock).await? {
        Ok(admitted) => admitted,
        Err(cause) => {
            return Ok(DirectWriteOutcome {
                outcome: ApplyReceiptBatch::AuthorityLapsed(cause),
                alarm: None,
            });
        }
    };
    let mut items = Vec::new();
    let mut alarm = None;
    while let Some(step) = admitted.next_step() {
        let mut applied = fleet_mail::direct_receipt_batch::apply_admitted_step(step, ids).await?;
        let mut wake_changes = Vec::new();
        settle_step_wake(
            admitted.transaction_mut(),
            &mut applied,
            ids,
            &mut wake_changes,
        )
        .await?;
        after_step()?;
        alarm = alarm.or(applied.alarm);
        items.push(SettledReceiptItem {
            wake_changes,
            message_id: applied.outcome.message_id,
            outcome: applied.outcome.outcome,
        });
    }
    Ok(DirectWriteOutcome {
        outcome: ApplyReceiptBatch::Settled(items),
        alarm,
    })
}

async fn settle_step_wake<T: CentralTransaction>(
    transaction: &mut T,
    written: &mut DirectWriteOutcome<fleet_mail::direct_receipt_batch::AppliedReceiptItem>,
    ids: &dyn IdSource,
    changes: &mut Vec<fleet_contracts::WakeChange>,
) -> Result<(), DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    if let Some(held) = written.outcome.held_wake_not_known.take() {
        let mut engine_ids = EngineIds(ids);
        let mut context = Context {
            now: held.settled_at,
            ids: &mut engine_ids,
        };
        let mut service = S4aWakeService::in_transaction(transaction);
        let moved = service
            .settle_wake_mail(&held.message_id, WakeMailOutcome::NotKnown, &mut context)
            .await?;
        changes.extend(service.into_changes());
        match moved {
            WakeMailSettlement::Advanced => {
                written.outcome.outcome = SettledReceiptOutcome::Applied {
                    ready: None,
                    retired_recipient: None,
                };
                written.alarm = Some(EngineAlarmPlan::Recompute);
            }
            WakeMailSettlement::Unchanged | WakeMailSettlement::Held => {
                written.outcome.outcome =
                    SettledReceiptOutcome::Stop(ReceiptResult::AlreadySettled);
            }
            WakeMailSettlement::NoDelivery => {
                written.outcome.outcome = SettledReceiptOutcome::Stop(ReceiptResult::NotApplicable);
            }
        }
        return Ok(());
    }
    let settled = match (
        written.outcome.settled_wake.take(),
        written.outcome.held_wake_refusal.take(),
    ) {
        (Some(settled), _) => Some((settled.message_id, settled.outcome, settled.settled_at)),
        (None, Some(held)) => {
            if !S4aWakeService::in_transaction(transaction)
                .hand_off_in_flight(&held.message_id)
                .await?
            {
                return Ok(());
            }
            written.outcome.outcome = refuse_held_wake(transaction, &held).await?;
            Some((
                held.message_id,
                SettledWakeOutcome::Refused(held.reason),
                held.refused_at,
            ))
        }
        (None, None) => None,
    };
    let Some((message_id, outcome, settled_at)) = settled else {
        return Ok(());
    };
    if advance_delivery(transaction, &message_id, outcome, settled_at, ids, changes).await? {
        written.alarm = Some(EngineAlarmPlan::Recompute);
    }
    Ok(())
}

/// Moves the delivery in flight under `message_id`; whether its due entry may have changed.
async fn advance_delivery<T: CentralTransaction>(
    transaction: &mut T,
    message_id: &MessageId,
    outcome: SettledWakeOutcome,
    settled_at: EngineTime,
    ids: &dyn IdSource,
    changes: &mut Vec<fleet_contracts::WakeChange>,
) -> Result<bool, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let outcome = match outcome {
        SettledWakeOutcome::Delivered => WakeMailOutcome::Delivered,
        SettledWakeOutcome::Seen { completed_at } => WakeMailOutcome::Seen { completed_at },
        SettledWakeOutcome::Refused(refusal) => WakeMailOutcome::Refused(refusal),
        SettledWakeOutcome::Expired => WakeMailOutcome::Expired,
    };
    let mut engine_ids = EngineIds(ids);
    let mut context = Context {
        now: settled_at,
        ids: &mut engine_ids,
    };
    let mut service = S4aWakeService::in_transaction(transaction);
    let moved = service
        .settle_wake_mail(message_id, outcome, &mut context)
        .await?;
    changes.extend(service.into_changes());
    Ok(match moved {
        WakeMailSettlement::Advanced | WakeMailSettlement::Held => true,
        WakeMailSettlement::NoDelivery | WakeMailSettlement::Unchanged => false,
    })
}

/// One S4a wake operation from a proven caller, for test fixtures that drive the service
/// through a host before its link operations exist.
#[cfg(feature = "test-support")]
pub struct S4aWakeCommand {
    pub(crate) caller: fleet_wakes::WakeCaller,
    pub(crate) operation: workspace_model::s4a_wake_wire::WakeOperation,
    /// Read only inside the lent transaction.
    pub(crate) clock: Arc<dyn fleet_runtime_ports::Clock>,
    pub(crate) ids: Arc<dyn IdSource>,
}

#[cfg(feature = "test-support")]
impl S4aWakeCommand {
    pub async fn apply<T: CentralTransaction + Send>(
        self,
        transaction: &mut T,
    ) -> Result<
        DirectWriteOutcome<workspace_model::s4a_wake_wire::WakeCommandReply>,
        DirectApplyFailure,
    >
    where
        <T::Database as Database>::Arguments: IntoArguments<T::Database>,
        String:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<String>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
    {
        let mut ids = EngineIds(self.ids.as_ref());
        let mut context = Context {
            now: super::transaction_now(self.clock.as_ref())?,
            ids: &mut ids,
        };
        let reply = S4aWakeService::in_transaction(transaction)
            .execute(&self.caller, self.operation, &mut context, |tx, address| {
                use fleet_identity_protocol::SessionRecipientStanding;
                use fleet_runtime_ports::workspace_decode_error::corrupt;
                use sqlx_core::{query::query, row::Row};
                Box::pin(async move {
                    let stored = query::<T::Database>(
                        "SELECT s.central_session_id \
                         FROM actor_machine_sessions AS s \
                         JOIN login_machine_approvals AS e ON e.approval_id = s.current_enrollment_id \
                         WHERE s.current_machine_id=? AND s.current_agent_session_id=? \
                           AND s.session_state='active' \
                           AND e.state='enrolled' AND e.ended_at IS NULL",
                    )
                        .bind(address.machine_id.to_string())
                        .bind(address.session_id.to_string())
                        .fetch_optional(tx.executor())
                        .await.map_err(|_| central_storage::StoreFailure::Unavailable)?;
                    match stored {
                        None => Ok(SessionRecipientStanding::Missing),
                        Some(row) => {
                            let id: String = row.try_get("central_session_id").map_err(|_| corrupt("fixture recipient"))?;
                            Ok(SessionRecipientStanding::Live {
                                session_id: id.parse().map_err(|_| corrupt("fixture recipient id"))?,
                            })
                        }
                    }
                })
            })
            .await?;
        Ok(DirectWriteOutcome {
            outcome: reply,
            alarm: Some(EngineAlarmPlan::Recompute),
        })
    }
}
