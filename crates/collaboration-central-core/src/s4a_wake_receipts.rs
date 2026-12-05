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
use fleet_mail::{ApplyReceipt, RestoredMailReceipt, SettledWakeOutcome, refuse_held_wake};
use fleet_runtime_ports::{Clock, IdSource};
use fleet_wakes::{S4aWakeService, WakeMailOutcome, WakeMailSettlement};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
#[cfg(feature = "test-support")]
use std::sync::Arc;
use workspace_ids::MessageId;

/// Applies a receipt and, when it settled a wake mail message, advances the delivery that
/// handed the message off, before the host commits. The engine alarm is recomputed when the
/// delivery moved, since its due entry may have changed.
pub async fn apply_receipt_with_wakes<T: CentralTransaction>(
    transaction: &mut T,
    receipt: RestoredMailReceipt,
    clock: &dyn Clock,
    ids: &dyn IdSource,
) -> Result<DirectWriteOutcome<ApplyReceipt>, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let applied =
        fleet_mail::direct_store_writes::apply_receipt(transaction, receipt, clock, ids).await?;
    let mut written = DirectWriteOutcome {
        outcome: applied.outcome.outcome,
        alarm: applied.alarm,
    };
    let settled = match (
        applied.outcome.settled_wake,
        applied.outcome.held_wake_refusal,
    ) {
        (Some(settled), _) => Some((settled.message_id, settled.outcome, settled.settled_at)),
        (None, Some(held)) => {
            if !S4aWakeService::in_transaction(transaction)
                .hand_off_in_flight(&held.message_id)
                .await?
            {
                return Ok(written);
            }
            written.outcome = refuse_held_wake(transaction, &held).await?;
            Some((
                held.message_id,
                SettledWakeOutcome::Refused(held.reason),
                held.refused_at,
            ))
        }
        (None, None) => None,
    };
    let Some((message_id, outcome, settled_at)) = settled else {
        return Ok(written);
    };
    if advance_delivery(transaction, &message_id, outcome, settled_at, ids).await? {
        written.alarm = Some(EngineAlarmPlan::Recompute);
    }
    Ok(written)
}

/// Moves the delivery in flight under `message_id`; whether its due entry may have changed.
async fn advance_delivery<T: CentralTransaction>(
    transaction: &mut T,
    message_id: &MessageId,
    outcome: SettledWakeOutcome,
    settled_at: EngineTime,
    ids: &dyn IdSource,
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
    let moved = S4aWakeService::in_transaction(transaction)
        .settle_wake_mail(message_id, outcome, &mut context)
        .await?;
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
