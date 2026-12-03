//! Central's engine work on a due S4a delivery. A delivery is due for two reasons: its single
//! retry is due, or the window of the wake offer its hand-off waits on has ended. The retry is
//! handed off again under a fresh wake mail message, so an outcome for the earlier message can
//! never settle it, and only while its wake still wants it: a wake past its end finishes on its
//! time limit and a paused, cancelled or timed-out wake discards it. An offer Central expired
//! leaves the hand-off's result lost (uncertain) even when the step after the expiry never ran.
use super::S4aWakeService;
use super::engine::{S4aDueResult, machine_fault};
use super::handoff::HandoffPorts;
use super::settlement::{WakeMailOutcome, WakeMailSettlement};
use crate::s4a_delivery_machine::{
    DeliveryEvent, DeliveryState, WakeDelivery, WakeDeliveryMachine,
};
use crate::s4a_delivery_store_rows::DeliveryRecord;
use crate::s4a_wake_machine::{WakeEvent, WakeMachine};
use crate::s4a_wake_model::{TrackedWake, mint};
use crate::s4a_wake_repository::OfferWindow;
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
use workspace_ids::WakeId;
use workspace_model::automation_timing::{DeliveryId, FinishReason, WakeState};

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
    /// The delivery's due row at `occurrence` went off: its retry, or its offer's window end.
    pub async fn handle_due_delivery(
        &mut self,
        delivery_id: &DeliveryId,
        occurrence: EngineTime,
        ports: HandoffPorts<'_>,
        context: &mut Context<'_>,
    ) -> Result<S4aDueResult, StoreFailure> {
        let Some(stored) = self.repository.delivery(delivery_id).await? else {
            self.repository
                .remove_delivery_due(delivery_id, context.now)
                .await?;
            return Ok(S4aDueResult::Stale);
        };
        let wake_id: WakeId = stored
            .wake_id
            .clone()
            .try_into()
            .map_err(|_| corrupt("automation_wake_deliveries.wake_id"))?;
        let Some(wake) = self.repository.wake(&wake_id).await? else {
            return Err(corrupt("automation_wake_deliveries.wake_id"));
        };
        let prior = stored.decode(&wake.wake.definition.creator)?;
        if context.now < occurrence {
            return Ok(S4aDueResult::Stale);
        }
        match prior.delivery.state {
            DeliveryState::Dispatching { .. } => {
                match self.repository.offer_window(&prior.delivery).await? {
                    Some(OfferWindow::Expired(ends_at)) if ends_at == occurrence => {
                        let message_id = prior.delivery.handoff.message_id.clone();
                        if self
                            .settle_wake_mail(&message_id, WakeMailOutcome::Expired, context)
                            .await?
                            == WakeMailSettlement::Advanced
                        {
                            return Ok(S4aDueResult::Applied {
                                offered: None,
                                fired: false,
                            });
                        }
                    }
                    Some(OfferWindow::Queued(ends_at)) if ends_at == occurrence => {
                        return Ok(S4aDueResult::OfferAwaitingExpiry);
                    }
                    Some(OfferWindow::Queued(_) | OfferWindow::Expired(_)) | None => {}
                }
            }
            DeliveryState::Retryable { next_retry_at, .. } if next_retry_at == occurrence => {
                return self.retry(wake, prior, ports, context).await;
            }
            DeliveryState::Pending { .. }
            | DeliveryState::Retryable { .. }
            | DeliveryState::Accepted { .. }
            | DeliveryState::Failed { .. }
            | DeliveryState::Retired { .. }
            | DeliveryState::Uncertain { .. }
            | DeliveryState::Discarded { .. } => {}
        }
        // The row no longer stands for this delivery: its entry follows the owner again.
        let current = match self.repository.delivery(delivery_id).await? {
            Some(stored) => stored.decode(&wake.wake.definition.creator)?,
            None => prior,
        };
        self.repository
            .resync_delivery_due(&current, context.now)
            .await?;
        Ok(S4aDueResult::Stale)
    }

    /// The delivery's single retry, unless its wake no longer wants it.
    async fn retry(
        &mut self,
        wake: WakeRecord,
        prior: DeliveryRecord,
        ports: HandoffPorts<'_>,
        context: &mut Context<'_>,
    ) -> Result<S4aDueResult, StoreFailure> {
        check_handoff(&wake.wake, &prior.delivery)?;
        let ended = context.now >= wake.wake.definition.expires_at;
        match (wake.wake.state, ended) {
            (WakeState::Active | WakeState::Paused, true) => {
                let wake = self.finish_on_time_limit(&wake, context).await?;
                return self.discard_retry(&wake, &prior, context).await;
            }
            (
                WakeState::Paused
                | WakeState::Cancelled
                | WakeState::Finished {
                    reason: FinishReason::TimeLimit,
                },
                _,
            ) => return self.discard_retry(&wake, &prior, context).await,
            (WakeState::Active, false)
            | (
                WakeState::Finished {
                    reason: FinishReason::Completed,
                },
                _,
            ) => {}
        }
        let mut pending = match WakeDeliveryMachine::transition(
            &prior.delivery,
            DeliveryEvent::RetryDue,
            context,
        ) {
            Ok((pending, _)) => pending,
            Err(TransitionError::Stale) => return Ok(S4aDueResult::Stale),
            Err(error) => {
                return Err(machine_fault(error, "automation_wake_deliveries.state"));
            }
        };
        let DeliveryState::Pending { next_attempt } = pending.state else {
            return Err(corrupt("automation_wake_deliveries.state"));
        };
        pending.handoff.message_id = mint(context.ids).map_err(|refusal| {
            machine_fault(
                TransitionError::Domain(refusal),
                "injected message identifier",
            )
        })?;
        let handed_off = self
            .hand_off(&pending, next_attempt, ports, context)
            .await?;
        // The offer is queued first, so the delivery's due entry is published at its window.
        let offered = match &handed_off.offer {
            Some(request) => Some(
                self.queue_offer(request, ports.plan_offer, context.now)
                    .await?,
            ),
            None => None,
        };
        let next = DeliveryRecord {
            delivery: handed_off.delivery,
            updated_at: context.now.max(prior.updated_at),
            ..prior.clone()
        };
        self.repository.redispatch_delivery(&prior, &next).await?;
        self.record_delivery_change(
            &wake,
            &next,
            "delivery_retried",
            json!({
                "deliveryId": next.delivery.delivery_id,
                "attempt": next_attempt,
            }),
            context,
        )
        .await?;
        Ok(S4aDueResult::Applied {
            offered,
            fired: false,
        })
    }

    /// A wake still holding its slot past its end finishes on its time limit now, exactly as
    /// its own end-time row would have finished it.
    async fn finish_on_time_limit(
        &mut self,
        wake: &WakeRecord,
        context: &mut Context<'_>,
    ) -> Result<WakeRecord, StoreFailure> {
        let (next, effects) =
            WakeMachine::transition(&wake.wake, WakeEvent::EndTimeReached, context)
                .map_err(|error| machine_fault(error, "automation_wakes.state"))?;
        self.stop_deliveries(wake, &effects, context).await?;
        self.record_change(wake, next, "time_limit", context, json!({}))
            .await
    }

    /// The retry its wake no longer wants is discarded: it never left Central again.
    async fn discard_retry(
        &mut self,
        wake: &WakeRecord,
        prior: &DeliveryRecord,
        context: &mut Context<'_>,
    ) -> Result<S4aDueResult, StoreFailure> {
        let applied = S4aDueResult::Applied {
            offered: None,
            fired: false,
        };
        let Some(stored) = self
            .repository
            .delivery(&prior.delivery.delivery_id)
            .await?
        else {
            return Err(corrupt("automation_wake_deliveries.delivery_id"));
        };
        let current = stored.decode(&wake.wake.definition.creator)?;
        // Stopping the wake may already have discarded it.
        if !matches!(current.delivery.state, DeliveryState::Retryable { .. }) {
            return Ok(applied);
        }
        let (delivery, _) = WakeDeliveryMachine::transition(
            &current.delivery,
            DeliveryEvent::WakePausedOrCancelled,
            context,
        )
        .map_err(|error| machine_fault(error, "automation_wake_deliveries.state"))?;
        let next = DeliveryRecord {
            delivery,
            updated_at: context.now.max(current.updated_at),
            ..current.clone()
        };
        self.repository.update_delivery(&current, &next).await?;
        self.record_delivery_change(
            wake,
            &next,
            "delivery_discarded",
            json!({ "deliveryId": next.delivery.delivery_id }),
            context,
        )
        .await?;
        Ok(applied)
    }
}

/// A retry hands off exactly the message its wake says: the same wake, target, text, mode and
/// session guard. A saved hand-off that says otherwise is damaged.
fn check_handoff(wake: &TrackedWake, delivery: &WakeDelivery) -> Result<(), StoreFailure> {
    let definition = &wake.definition;
    let message = &definition.message;
    let handoff = &delivery.handoff;
    if handoff.origin.wake_id != definition.wake_id
        || handoff.target != message.target
        || handoff.text != message.text
        || handoff.delivery != message.delivery
        || handoff.generation_guard != message.generation_guard
    {
        return Err(corrupt("automation_wake_deliveries.handoff_json"));
    }
    Ok(())
}

/// `wake` as it sees `delivery` now.
pub(super) fn show_delivery(
    wake: &TrackedWake,
    delivery: &WakeDelivery,
    context: &mut Context<'_>,
) -> Result<TrackedWake, StoreFailure> {
    let event = WakeEvent::DeliveryChanged {
        delivery_id: delivery.delivery_id.clone(),
        view: delivery.state.wake_view(),
    };
    match WakeMachine::transition(wake, event, context) {
        Ok((next, _)) => Ok(next),
        // An older delivery than the wake's latest leaves the wake as it is.
        Err(TransitionError::Stale) => Ok(wake.clone()),
        Err(error) => Err(machine_fault(error, "automation_wakes.delivery_link_json")),
    }
}
