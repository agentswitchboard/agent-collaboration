//! One hand-off of a delivery attempt. Before a wake mail message is queued, Central checks what
//! it knows of the target: a session no longer registered is gone, a session whose incarnation
//! is not the one the wake was made for is a generation mismatch, and a Router not connected to
//! Central now is a known non-submission the delivery's single retry may overcome. Only a
//! hand-off that passes all three queues its offer, in the same transaction as the delivery.
use super::S4aWakeService;
use super::engine::machine_fault;
use crate::s4a_delivery_machine::{
    DeliveryEffect, DeliveryEvent, WakeDelivery, WakeDeliveryMachine,
};
use crate::s4a_handoff::{HandoffOutcome, HandoffRequest, PermanentFailure, TemporaryFailure};
use central_engine_model::{Context, EngineTime, Machine};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_contracts::MailDeliveryReady;
use fleet_engine::apply_guarded_statements;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{MachineId, MessageId};
use workspace_model::central_mail::{MessageBody, MessageRecord};

/// Plans the queued wake mail message for one hand-off: the mail owner's planner, passed in by
/// the composition that may use both owners.
pub type PlanWakeOffer<'plan> =
    &'plan (dyn Fn(&MessageRecord) -> Result<Vec<GuardedStatement>, StoreFailure> + Sync);

/// Plans the expiry, at the given time, of a queued wake mail message whose window has ended:
/// the mail owner's planner, passed in by the composition that may use both owners.
pub type ExpireWakeOffer<'plan> =
    &'plan (dyn Fn(&MessageId, EngineTime) -> Result<Vec<GuardedStatement>, StoreFailure> + Sync);

/// Whether the host holds a live link to a Router now.
pub type MachineConnected<'probe> = &'probe (dyn Fn(&MachineId) -> bool + Sync);

/// What a delivery's engine work needs from outside the wake owner: the mail owner's offer
/// and expiry planners, and the host's knowledge of which Routers are connected.
#[derive(Clone, Copy)]
pub struct DeliveryPorts<'ports> {
    pub plan_offer: PlanWakeOffer<'ports>,
    pub expire_offer: ExpireWakeOffer<'ports>,
    pub machine_connected: MachineConnected<'ports>,
}

/// One hand-off made: the delivery as it now stands, and the offer to queue when one goes out.
pub(super) struct HandedOff {
    pub(super) delivery: WakeDelivery,
    pub(super) offer: Option<HandoffRequest>,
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
    /// Dispatches `pending` as `attempt`. When the target cannot take the hand-off now, the
    /// attempt settles at once with that outcome and no offer is queued.
    pub(super) async fn hand_off(
        &mut self,
        pending: &WakeDelivery,
        attempt: u32,
        ports: DeliveryPorts<'_>,
        context: &mut Context<'_>,
    ) -> Result<HandedOff, StoreFailure> {
        let (delivery, request) = dispatch(pending, attempt, context)?;
        let Some(outcome) = self.refusal_before_offer(&request, ports).await? else {
            return Ok(HandedOff {
                delivery,
                offer: Some(request),
            });
        };
        let column = "automation_wake_deliveries.state";
        let (delivery, _) = WakeDeliveryMachine::transition(
            &delivery,
            DeliveryEvent::Outcome { attempt, outcome },
            context,
        )
        .map_err(|error| machine_fault(error, column))?;
        Ok(HandedOff {
            delivery,
            offer: None,
        })
    }

    /// What Central already knows stops the hand-off, checked in the order a later fix could
    /// never overcome first: the session, its incarnation, then the Router's link.
    async fn refusal_before_offer(
        &mut self,
        request: &HandoffRequest,
        ports: DeliveryPorts<'_>,
    ) -> Result<Option<HandoffOutcome>, StoreFailure> {
        let permanent = |reason| Some(HandoffOutcome::PermanentFailure { reason });
        let Some(live) = self.repository.live_session(&request.target).await? else {
            return Ok(permanent(PermanentFailure::SessionGone));
        };
        if request
            .generation_guard
            .as_ref()
            .is_some_and(|expected| expected.as_str() != live)
        {
            return Ok(permanent(PermanentFailure::GenerationMismatch));
        }
        if !(ports.machine_connected)(&request.target.machine_id) {
            return Ok(Some(HandoffOutcome::KnownNotSubmitted {
                reason: TemporaryFailure::MachineNotConnected,
            }));
        }
        Ok(None)
    }

    /// Queues the hand-off's wake mail message in this transaction.
    pub(super) async fn queue_offer(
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
                delivery: Some(request.delivery),
                generation_guard: request.generation_guard.clone(),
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
