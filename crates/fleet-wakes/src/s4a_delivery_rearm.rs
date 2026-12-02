#![deny(clippy::wildcard_enum_match_arm)]
//! The owner's re-arm of a retired wake delivery, decided against its wake: the wake never
//! has two open deliveries (R6) and nothing is delivered at or after its end (CO2).
//!
//! Retiring a delivery frees its wake to create a newer one, so the delivery alone cannot
//! tell whether re-arming it is safe. The delivery machine only re-arms with a
//! [`RearmApproval`], and only [`rearm_retired_delivery`] issues one.
use crate::s4a_delivery_machine::{DeliveryEvent, WakeDelivery, WakeDeliveryMachine};
use crate::s4a_wake_model::{TrackedWake, WakeCaller, WakeRefusal};
use central_engine_model::{Context, Machine, TransitionError};
use workspace_model::automation_timing::{DeliveryId, FinishReason, WakeState};

/// Permission to re-arm one retired delivery, held only after its wake allowed it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RearmApproval {
    pub(crate) delivery_id: DeliveryId,
    pub(crate) by: WakeCaller,
}

/// Re-arms `delivery` as `Pending` and shows its wake the delivery waiting again, or refuses.
///
/// Only the owner may re-arm. The wake must still be the one that may deliver: active, or a
/// one-shot that completed by firing this delivery, and before its end. The delivery must be
/// the wake's latest, and the wake must have no other open delivery.
pub fn rearm_retired_delivery(
    wake: &TrackedWake,
    delivery: &WakeDelivery,
    by: &WakeCaller,
    context: &mut Context<'_>,
) -> Result<(TrackedWake, WakeDelivery), TransitionError<WakeRefusal>> {
    let refuse = |refusal| Err(TransitionError::Domain(refusal));
    if !by.is_owner() {
        return refuse(WakeRefusal::NotAuthorized);
    }
    match wake.state {
        WakeState::Active
        | WakeState::Finished {
            reason: FinishReason::Completed,
        } => {}
        WakeState::Paused
        | WakeState::Cancelled
        | WakeState::Finished {
            reason: FinishReason::TimeLimit,
        } => {
            return refuse(WakeRefusal::InvalidState {
                current: wake.state,
                required: WakeState::Active,
            });
        }
    }
    if context.now >= wake.definition.expires_at {
        return refuse(WakeRefusal::WakeExpired);
    }
    let Some(link) = wake.delivery.as_ref() else {
        return refuse(WakeRefusal::DeliverySuperseded);
    };
    if link.delivery_id != delivery.delivery_id
        || delivery.handoff.origin.wake_id != wake.definition.wake_id
    {
        return refuse(WakeRefusal::DeliverySuperseded);
    }
    if link.view.is_open() {
        return refuse(WakeRefusal::DeliveryAlreadyOpen);
    }
    let approval = RearmApproval {
        delivery_id: delivery.delivery_id.clone(),
        by: by.clone(),
    };
    let (rearmed, _) =
        WakeDeliveryMachine::transition(delivery, DeliveryEvent::AdminRetry(approval), context)?;
    let mut next = wake.clone();
    if let Some(link) = next.delivery.as_mut() {
        link.view = rearmed.state.wake_view();
    }
    Ok((next, rearmed))
}

#[cfg(test)]
#[path = "s4a_delivery_rearm_test.rs"]
mod tests;
