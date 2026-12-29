#![deny(clippy::wildcard_enum_match_arm)]
//! Re-arming a retired wake delivery is decided against its wake. The wake never
//! has two open deliveries (R6) and nothing is delivered at or after its end (CO2).
//!
//! Retiring a delivery frees its wake to create a newer one, so the delivery alone cannot
//! tell whether re-arming it is safe. The delivery machine only re-arms with a
//! [`RearmApproval`], and only [`rearm_retired_delivery`] issues one.
use crate::s4a_delivery_machine::{
    DeliveryEvent, RearmApproval, WakeDelivery, WakeDeliveryMachine,
};
use crate::s4a_wake_model::{TrackedWake, WakeCaller, WakeRefusal};
use central_engine_model::{Context, Machine, TransitionError};
use workspace_model::automation_timing::{FinishReason, WakeState};

/// Re-arms `delivery` as `Pending` and shows its wake the delivery waiting again, or refuses.
///
/// Only the owner or creator may re-arm before the wake's `expires_at`. The wake must still be
/// one that may deliver: active, or finished as completed — a one-shot that completed by
/// firing this delivery, or a repeating wake whose final tick this delivery was. The delivery
/// must be the wake's latest, and the wake must have no other open delivery.
pub fn rearm_retired_delivery(
    wake: &TrackedWake,
    delivery: &WakeDelivery,
    by: &WakeCaller,
    context: &mut Context<'_>,
) -> Result<(TrackedWake, WakeDelivery), TransitionError<WakeRefusal>> {
    let refuse = |refusal| Err(TransitionError::Domain(refusal));
    if !by.is_owner_or_creator(&wake.definition.creator) {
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
