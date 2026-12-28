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
use workspace_ids::{CentralSessionId, MachineId, MessageId, SessionRef};
use workspace_model::central_mail::{MessageBody, MessageRecord};

/// Plans the queued wake mail message for one hand-off: the mail owner's planner, passed in by
/// the composition that may use both owners.
pub type PlanWakeOffer<'plan> = &'plan (
           dyn Fn(
    &MessageRecord,
    Option<&CentralSessionId>,
) -> Result<fleet_engine::DueWritePlan, StoreFailure>
               + Sync
       );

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

/// A resolved hand-off offer carrying the target session's live attachment address and stable id.
pub(super) struct ResolvedOffer {
    pub(super) request: HandoffRequest,
    pub(super) target: SessionRef,
    pub(super) target_central_session_id: Option<CentralSessionId>,
}

/// One hand-off made: the delivery as it now stands, and the offer to queue when one goes out.
pub(super) struct HandedOff {
    pub(super) delivery: WakeDelivery,
    pub(super) offer: Option<ResolvedOffer>,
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
        target_central_session_id: Option<&CentralSessionId>,
        attempt: u32,
        ports: DeliveryPorts<'_>,
        context: &mut Context<'_>,
    ) -> Result<HandedOff, StoreFailure> {
        let (delivery, request) = dispatch(pending, attempt, context)?;
        let outcome = match self
            .resolve_handoff_target(&request, target_central_session_id, ports)
            .await?
        {
            Ok((target, resolved_central_id)) => {
                return Ok(HandedOff {
                    delivery,
                    offer: Some(ResolvedOffer {
                        request,
                        target,
                        target_central_session_id: resolved_central_id,
                    }),
                });
            }
            Err(outcome) => outcome,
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

    /// Resolves the live target attachment for this hand-off, checking in the order a later fix
    /// could never overcome first: terminal session state, incarnation guard, detachment/link.
    async fn resolve_handoff_target(
        &mut self,
        request: &HandoffRequest,
        target_central_session_id: Option<&CentralSessionId>,
        ports: DeliveryPorts<'_>,
    ) -> Result<Result<(SessionRef, Option<CentralSessionId>), HandoffOutcome>, StoreFailure> {
        let permanent = |reason| Err(HandoffOutcome::PermanentFailure { reason });
        let route = match target_central_session_id {
            Some(central_id) => match self.repository.session_route(central_id).await? {
                Some(route) => Some(route),
                None => self.repository.live_session_route(&request.target).await?,
            },
            None => self.repository.live_session_route(&request.target).await?,
        };
        let Some(route) = route else {
            return Ok(permanent(PermanentFailure::SessionGone));
        };
        if route.session_state == "closed" {
            return Ok(permanent(PermanentFailure::SessionClosed));
        }
        if route.session_state != "active" {
            return Ok(permanent(PermanentFailure::SessionGone));
        }
        if request
            .generation_guard
            .as_ref()
            .is_some_and(|expected| expected.as_str() != route.central_session_id)
        {
            return Ok(permanent(PermanentFailure::GenerationMismatch));
        }
        let resolved_central: CentralSessionId = route
            .central_session_id
            .parse()
            .map_err(|_| corrupt("actor_machine_sessions.central_session_id"))?;
        if route.enrollment_state.as_deref() != Some("enrolled")
            || route.enrollment_ended_at.is_some()
        {
            return Ok(Err(HandoffOutcome::KnownNotSubmitted {
                reason: TemporaryFailure::MachineNotConnected,
            }));
        }
        let resolved_target = SessionRef {
            machine_id: route
                .current_machine_id
                .parse()
                .map_err(|_| corrupt("actor_machine_sessions.current_machine_id"))?,
            session_id: route
                .current_agent_session_id
                .try_into()
                .map_err(|_| corrupt("actor_machine_sessions.current_agent_session_id"))?,
        };
        if !(ports.machine_connected)(&resolved_target.machine_id) {
            return Ok(Err(HandoffOutcome::KnownNotSubmitted {
                reason: TemporaryFailure::MachineNotConnected,
            }));
        }
        Ok(Ok((resolved_target, Some(resolved_central))))
    }

    /// Queues the hand-off's wake mail message in this transaction.
    pub(super) async fn queue_offer(
        &mut self,
        offer: &ResolvedOffer,
        plan_offer: PlanWakeOffer<'_>,
        now: EngineTime,
    ) -> Result<MailDeliveryReady, StoreFailure> {
        let request = &offer.request;
        let message = MessageRecord::queued_central(
            request.message_id.clone(),
            offer.target.clone(),
            MessageBody::Wake {
                wake_id: request.origin.wake_id.clone(),
                text: request.text.clone(),
                delivery: Some(request.delivery),
                generation_guard: request.generation_guard.clone(),
            },
            now,
        );
        apply_guarded_statements(
            self.repository.tx,
            // The checked delivery transaction owns alarm publication for the offer as well.
            plan_offer(&message, offer.target_central_session_id.as_ref())?
                .into_batch()
                .statements,
        )
        .await?;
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
