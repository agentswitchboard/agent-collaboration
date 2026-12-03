//! Central's engine work on S4a wakes: a due wake fires its occurrence or reaches its end, and
//! a delivery whose single retry is due is handed off again. Each runs inside the transaction
//! the host lent for that one due row; the hand-off's wake mail message is queued in the same
//! transaction through the mail owner's planner, so the delivery and its offer commit together.
use super::S4aWakeService;
use super::central_fault;
use crate::s4a_delivery_machine::{
    DeliveryEffect, DeliveryEvent, DeliveryState, WakeDelivery, WakeDeliveryMachine,
};
use crate::s4a_delivery_store_rows::DeliveryRecord;
use crate::s4a_handoff::HandoffRequest;
use crate::s4a_wake_machine::{WakeEffect, WakeEvent, WakeMachine};
use crate::s4a_wake_model::{TrackedWake, WakeRefusal, mint};
use central_engine_model::{Context, EngineTime, Machine, TransitionError};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_contracts::MailDeliveryReady;
use fleet_engine::apply_guarded_statements;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use serde_json::json;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::WakeId;
use workspace_model::automation_timing::{DeliveryId, FinishReason, WakeState};
use workspace_model::central_mail::{MessageBody, MessageRecord};

/// Plans the queued wake mail message for one hand-off: the mail owner's planner, passed in by
/// the composition that may use both owners.
pub type PlanWakeOffer<'plan> =
    &'plan (dyn Fn(&MessageRecord) -> Result<Vec<GuardedStatement>, StoreFailure> + Sync);

/// What one due S4a row did.
#[derive(Debug, Eq, PartialEq)]
pub enum S4aDueResult {
    /// The row no longer stands for the stored wake or delivery; nothing was written.
    Stale,
    /// The change was written; `offered` names a wake mail message queued for the Router.
    Applied { offered: Option<MailDeliveryReady> },
}

fn machine_fault(error: TransitionError<WakeRefusal>, column: &str) -> StoreFailure {
    match error {
        TransitionError::Domain(refusal) => {
            central_fault(&refusal).unwrap_or_else(|| corrupt(column))
        }
        TransitionError::Stale | TransitionError::NotAllowed { .. } => corrupt(column),
    }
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
    /// The wake's due row at `occurrence` went off. The wake fires that occurrence, or finishes
    /// on its time limit when the row stood for its end. A first delivery is dispatched as
    /// attempt 1 at once and its wake mail message queued; an occurrence that finds the latest
    /// delivery still open only extends what that delivery covers.
    pub async fn fire_due_wake(
        &mut self,
        wake_id: &WakeId,
        occurrence: EngineTime,
        plan_offer: PlanWakeOffer<'_>,
        context: &mut Context<'_>,
    ) -> Result<S4aDueResult, StoreFailure> {
        let Some(prior) = self.repository.wake(wake_id).await? else {
            return Ok(S4aDueResult::Stale);
        };
        if WakeMachine::next_due(&prior.wake) != Some(occurrence) || context.now < occurrence {
            return Ok(S4aDueResult::Stale);
        }
        let event = if occurrence >= prior.wake.definition.expires_at {
            WakeEvent::EndTimeReached
        } else {
            WakeEvent::DueReached { occurrence }
        };
        let (mut next, effects) = match WakeMachine::transition(&prior.wake, event, context) {
            Ok(step) => step,
            Err(TransitionError::Stale) => return Ok(S4aDueResult::Stale),
            Err(error) => return Err(machine_fault(error, "automation_wakes.state")),
        };
        self.stop_deliveries(&prior, &effects, context).await?;
        let created = effects.into_iter().find_map(|effect| match effect {
            WakeEffect::CreateDelivery(created) => Some(created),
            WakeEffect::StopDelivery { .. }
            | WakeEffect::NotifyWaiters(_)
            | WakeEffect::Report(_) => None,
        });
        let dispatched = match created {
            Some(created) => {
                let pending = WakeDelivery::pending(
                    created.delivery_id,
                    prior.wake.definition.creator.clone(),
                    created.handoff,
                );
                let (delivery, request) = dispatch(&pending, 1, context)?;
                next = show_delivery(&next, &delivery, context)?;
                Some((delivery, request))
            }
            None => None,
        };
        let kind = match (next.state, &dispatched) {
            (
                WakeState::Finished {
                    reason: FinishReason::TimeLimit,
                },
                _,
            ) => "time_limit",
            (_, Some(_)) => "fired",
            (WakeState::Finished { .. }, None) => "finished",
            (WakeState::Active | WakeState::Paused | WakeState::Cancelled, None) => {
                "occurrence_covered"
            }
        };
        let record = self
            .record_change(
                &prior,
                next,
                kind,
                context,
                json!({ "occurrence": occurrence }),
            )
            .await?;
        let Some((delivery, request)) = dispatched else {
            return Ok(S4aDueResult::Applied { offered: None });
        };
        let Some(link) = &record.wake.delivery else {
            return Err(corrupt("automation_wakes.delivery_link_json"));
        };
        self.repository
            .insert_delivery(&DeliveryRecord {
                delivery,
                covered_through_at: link.covered_through_at,
                created_at: context.now,
                updated_at: context.now,
            })
            .await?;
        let offered = self.queue_offer(&request, plan_offer, context.now).await?;
        Ok(S4aDueResult::Applied {
            offered: Some(offered),
        })
    }

    /// The delivery's single retry is due at `occurrence`: it is handed off again as its next
    /// attempt under a fresh wake mail message, so an outcome for the earlier message can
    /// never settle it.
    pub async fn retry_due_delivery(
        &mut self,
        delivery_id: &DeliveryId,
        occurrence: EngineTime,
        plan_offer: PlanWakeOffer<'_>,
        context: &mut Context<'_>,
    ) -> Result<S4aDueResult, StoreFailure> {
        let Some(stored) = self.repository.delivery(delivery_id).await? else {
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
        if WakeDeliveryMachine::next_due(&prior.delivery) != Some(occurrence)
            || context.now < occurrence
        {
            return Ok(S4aDueResult::Stale);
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
        let (delivery, request) = dispatch(&pending, next_attempt, context)?;
        let next = DeliveryRecord {
            delivery,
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
        let offered = self.queue_offer(&request, plan_offer, context.now).await?;
        Ok(S4aDueResult::Applied {
            offered: Some(offered),
        })
    }

    /// Queues the hand-off's wake mail message in this transaction.
    async fn queue_offer(
        &mut self,
        request: &HandoffRequest,
        plan_offer: PlanWakeOffer<'_>,
        now: EngineTime,
    ) -> Result<MailDeliveryReady, StoreFailure> {
        let message = MessageRecord::queued_central(
            request.message_id.clone(),
            request.target.clone(),
            MessageBody::Wake {
                wake_id: request.origin.wake_id.clone(),
                text: request.text.clone(),
            },
            now,
        );
        apply_guarded_statements(self.repository.tx, plan_offer(&message)?).await?;
        Ok(MailDeliveryReady::from(&message))
    }
}

/// Dispatches `pending` as `attempt`: the delivery is in flight and the request is handed off.
fn dispatch(
    pending: &WakeDelivery,
    attempt: u32,
    context: &mut Context<'_>,
) -> Result<(WakeDelivery, HandoffRequest), StoreFailure> {
    let column = "automation_wake_deliveries.state";
    let (delivery, effects) =
        WakeDeliveryMachine::transition(pending, DeliveryEvent::Dispatched { attempt }, context)
            .map_err(|error| machine_fault(error, column))?;
    let Some(DeliveryEffect::SubmitHandoff { request, .. }) = effects.into_iter().next() else {
        return Err(corrupt(column));
    };
    Ok((delivery, request))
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
