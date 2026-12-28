//! A wake mail message's settlement in Central's mail store moves the delivery that handed it
//! off. The Router's completed hand-over (`seen`) accepts the delivery; its refusal on the
//! session's behalf settles it as gone or as a known non-submission that may be retried once;
//! an offer Central expired unanswered leaves the hand-off's result lost (uncertain). Only the
//! attempt in flight under that very message moves: a delivery handed off again under a newer
//! message is not found by the older one, and any other state is left as it is.
use super::delivery_writes::{EXPIRED_24_HOURS, refusal_outcome};
use super::engine_due::show_delivery;
use super::{S4aWakeService, central_fault};
use crate::s4a_delivery_machine::{DeliveryEvent, DeliveryState, WakeDeliveryMachine};
use crate::s4a_delivery_store_rows::DeliveryRecord;
use crate::s4a_handoff::{HandoffOutcome, HandoffReceipt};
use crate::s4a_wake_store_rows::WakeRecord;
use central_engine_model::{Context, EngineTime, Machine, TransitionError};
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use serde_json::json;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{MessageId, WakeId};
use workspace_model::central_mail::MessageRefusal;

/// How a wake mail message settled in Central's mail store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeMailOutcome {
    /// The Router took the message into its inbox. The hand-off is still in flight, but the
    /// offer no longer waits on Central's window.
    Delivered,
    /// The Router completed the session's hand-over at `completed_at`.
    Seen { completed_at: EngineTime },
    /// The Router refused the message on the session's behalf.
    Refused(MessageRefusal),
    /// The Router reported that its session hand-over ended without a known outcome.
    NotKnown,
    /// Central expired the offer unanswered after its 24-hour window.
    Expired,
}

/// What a settled wake mail message did to S4a deliveries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeMailSettlement {
    /// No delivery's current hand-off is that message: a legacy timer wake, or an earlier
    /// attempt's message.
    NoDelivery,
    /// The delivery is no longer waiting on that message's outcome.
    Unchanged,
    /// The Router holds the message: the delivery stays in flight, with nothing due.
    Held,
    /// The delivery and its wake moved, with their due entries.
    Advanced,
}

impl<Transaction: CentralTransaction> S4aWakeService<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    /// Moves the delivery in flight under the wake mail message `message_id`, in the
    /// transaction that settled that message.
    pub async fn settle_wake_mail(
        &mut self,
        message_id: &MessageId,
        outcome: WakeMailOutcome,
        context: &mut Context<'_>,
    ) -> Result<WakeMailSettlement, StoreFailure> {
        let Some((wake, prior)) = self.delivery_of_message(message_id).await? else {
            return Ok(WakeMailSettlement::NoDelivery);
        };
        let DeliveryState::Dispatching { attempt, .. } = prior.delivery.state else {
            return Ok(WakeMailSettlement::Unchanged);
        };
        let outcome = match outcome {
            WakeMailOutcome::Delivered => {
                self.repository
                    .resync_delivery_due(&prior, context.now)
                    .await?;
                return Ok(WakeMailSettlement::Held);
            }
            WakeMailOutcome::Seen { completed_at } => HandoffOutcome::Accepted {
                receipt: HandoffReceipt {
                    message_id: message_id.clone(),
                    accepted_at: completed_at,
                },
            },
            WakeMailOutcome::Refused(refusal) => refusal_outcome(refusal),
            WakeMailOutcome::NotKnown | WakeMailOutcome::Expired => HandoffOutcome::Uncertain,
        };
        self.settle_attempt(&wake, &prior, attempt, outcome, context)
            .await
    }

    /// Settles the delivery's attempt in flight with `outcome`, and shows its wake.
    pub(super) async fn settle_attempt(
        &mut self,
        wake: &WakeRecord,
        prior: &DeliveryRecord,
        attempt: u32,
        outcome: HandoffOutcome,
        context: &mut Context<'_>,
    ) -> Result<WakeMailSettlement, StoreFailure> {
        let message_id = prior.delivery.handoff.message_id.clone();
        let event = DeliveryEvent::Outcome { attempt, outcome };
        let delivery = match WakeDeliveryMachine::transition(&prior.delivery, event, context) {
            Ok((delivery, _)) => delivery,
            Err(TransitionError::Stale) => return Ok(WakeMailSettlement::Unchanged),
            Err(TransitionError::Domain(refusal)) => {
                return Err(central_fault(&refusal)
                    .unwrap_or_else(|| corrupt("automation_wake_deliveries.state")));
            }
            Err(TransitionError::NotAllowed { .. }) => {
                return Err(corrupt("automation_wake_deliveries.state"));
            }
        };
        let next = DeliveryRecord {
            delivery,
            updated_at: context.now.max(prior.updated_at),
            ..prior.clone()
        };
        self.repository.update_delivery(prior, &next).await?;
        self.record_delivery_change(
            wake,
            &next,
            "delivery_settled",
            json!({
                "deliveryId": next.delivery.delivery_id,
                "messageId": message_id,
                "attempt": attempt,
            }),
            context,
        )
        .await?;
        Ok(WakeMailSettlement::Advanced)
    }

    /// Before a reconcile reads an in-flight delivery's evidence: when the delivery's offer
    /// can no longer tell it anything on its own, the hand-off's result is lost and the
    /// delivery becomes uncertain first. That is an offer Central expired before the delivery
    /// heard (its settlement step did not run), and an offer the Router took into custody
    /// whose session hand-over never came back, which leaves the delivery nothing due. Any
    /// other delivery is returned as it is.
    pub(super) async fn settle_unheard_offer(
        &mut self,
        wake: WakeRecord,
        prior: DeliveryRecord,
        context: &mut Context<'_>,
    ) -> Result<(WakeRecord, DeliveryRecord), StoreFailure> {
        let DeliveryState::Dispatching { attempt, .. } = prior.delivery.state else {
            return Ok((wake, prior));
        };
        let message_id = prior.delivery.handoff.message_id.clone();
        let lost = self
            .repository
            .mail_evidence(message_id.as_str())
            .await?
            .is_some_and(|mail| {
                matches!(
                    (
                        mail.state.as_str(),
                        mail.failure_reason.as_deref(),
                        mail.seen_completed_at.as_deref(),
                    ),
                    ("cancelled", Some(EXPIRED_24_HOURS), None) | ("delivered", None, None)
                )
            });
        if !lost {
            return Ok((wake, prior));
        }
        if self
            .settle_attempt(&wake, &prior, attempt, HandoffOutcome::Uncertain, context)
            .await?
            != WakeMailSettlement::Advanced
        {
            return Ok((wake, prior));
        }
        let wake_id = wake.wake.definition.wake_id.clone();
        let creator = wake.wake.definition.creator.clone();
        let (Some(wake), Some(stored)) = (
            self.repository.wake(&wake_id).await?,
            self.repository
                .delivery(&prior.delivery.delivery_id)
                .await?,
        ) else {
            return Err(corrupt("automation_wake_deliveries.wake_id"));
        };
        Ok((wake, stored.decode(&creator)?))
    }

    /// Shows the wake its delivery's new state and records the change with `kind`.
    pub(super) async fn record_delivery_change(
        &mut self,
        wake: &WakeRecord,
        delivery: &DeliveryRecord,
        kind: &'static str,
        payload: serde_json::Value,
        context: &mut Context<'_>,
    ) -> Result<WakeRecord, StoreFailure> {
        let next = show_delivery(&wake.wake, &delivery.delivery, context)?;
        self.record_change(wake, next, kind, context, payload).await
    }

    /// Whether a delivery's current hand-off is still unsettled under `message_id`: in flight,
    /// or uncertain after a reconcile found its custody lost. Only then may the Router's
    /// refusal of a message it already holds be written, so a later reconcile can read it.
    pub async fn hand_off_in_flight(
        &mut self,
        message_id: &MessageId,
    ) -> Result<bool, StoreFailure> {
        Ok(self
            .delivery_of_message(message_id)
            .await?
            .is_some_and(|(_, delivery)| {
                matches!(
                    delivery.delivery.state,
                    DeliveryState::Dispatching { .. } | DeliveryState::Uncertain { .. }
                )
            }))
    }

    /// The delivery whose current hand-off is `message_id`, with its wake.
    async fn delivery_of_message(
        &mut self,
        message_id: &MessageId,
    ) -> Result<Option<(WakeRecord, DeliveryRecord)>, StoreFailure> {
        let Some(stored) = self.repository.delivery_by_message(message_id).await? else {
            return Ok(None);
        };
        let wake_id: WakeId = stored
            .wake_id
            .clone()
            .try_into()
            .map_err(|_| corrupt("automation_wake_deliveries.wake_id"))?;
        let Some(wake) = self.repository.wake(&wake_id).await? else {
            return Err(corrupt("automation_wake_deliveries.wake_id"));
        };
        let delivery = stored.decode(&wake.wake.definition.creator)?;
        Ok(Some((wake, delivery)))
    }
}
