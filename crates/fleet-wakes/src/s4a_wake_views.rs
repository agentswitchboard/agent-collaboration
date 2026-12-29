#![deny(clippy::wildcard_enum_match_arm)]
//! What the S4a wire shows of a wake and its deliveries: the summary without the saved text,
//! one delivery, the first fire, and what a cancel did. A delivery that may have reached the
//! session is always said so.
use crate::s4a_delivery_machine::WakeDelivery;
use crate::s4a_delivery_store_rows::DeliveryRecord;
use crate::s4a_wake_machine::DeliveryReport;
use crate::s4a_wake_model::{DeliveryView, WakeCaller, WakeCreator};
use crate::s4a_wake_store_rows::WakeRecord;
use workspace_model::s4a_wake_wire::{
    CancelDeliveryOutcome, FirstFireView, WakeActor, WakeDeliveryState, WakeDeliveryView,
    WakeSummaryView,
};

pub(crate) fn actor(creator: &WakeCreator) -> WakeActor {
    match creator {
        WakeCreator::Session { session } => WakeActor::Session {
            session: session.clone(),
        },
        WakeCreator::Owner { person_id } => WakeActor::Owner {
            person_id: person_id.clone(),
        },
    }
}

/// The caller a wire actor names, once the boundary that received it proved it.
#[must_use]
pub fn proven_caller(actor: &WakeActor) -> WakeCaller {
    match actor {
        WakeActor::Session { session } => WakeCaller::Session {
            session: session.clone(),
        },
        WakeActor::Owner { person_id } => WakeCaller::Owner {
            person_id: person_id.clone(),
        },
    }
}

pub(crate) fn delivery_state(view: DeliveryView) -> WakeDeliveryState {
    match view {
        DeliveryView::Undispatched => WakeDeliveryState::Undispatched,
        DeliveryView::Dispatching => WakeDeliveryState::Dispatching,
        DeliveryView::Uncertain => WakeDeliveryState::Uncertain,
        DeliveryView::Accepted => WakeDeliveryState::Accepted,
        DeliveryView::NotDelivered { .. } => WakeDeliveryState::NotDelivered,
        DeliveryView::DiscardedPossiblyDelivered => WakeDeliveryState::DiscardedPossiblyDelivered,
    }
}

pub(crate) fn summary(record: &WakeRecord) -> WakeSummaryView {
    let wake = &record.wake;
    let definition = &wake.definition;
    WakeSummaryView {
        wake_id: definition.wake_id.clone(),
        creator: actor(&definition.creator),
        target: definition.message.target.clone(),
        delivery_mode: definition.message.delivery,
        generation_guard: definition.message.generation_guard.clone(),
        timing: definition.timing.clone(),
        created_at: definition.created_at,
        expires_at: definition.expires_at,
        state: wake.state,
        next_due_at: wake.next_due_at,
        first_fire: wake.first_fire.as_ref().map(|fire| FirstFireView {
            occurrence_id: fire.occurrence_id.clone(),
            due_at: fire.due_at,
            fired_at: fire.fired_at,
        }),
        latest_delivery: wake.delivery.as_ref().map(|link| WakeDeliveryView {
            delivery_id: link.delivery_id.clone(),
            wake_id: definition.wake_id.clone(),
            occurrence_id: link.occurrence_id.clone(),
            covered_through_at: link.covered_through_at,
            state: delivery_state(link.view),
            failure_reason: link.view.failure_reason(),
        }),
        latest_change_id: record.latest_change_id.clone(),
    }
}

pub(crate) fn delivery(record: &DeliveryRecord) -> WakeDeliveryView {
    let WakeDelivery {
        delivery_id,
        handoff,
        state,
        ..
    } = &record.delivery;
    WakeDeliveryView {
        delivery_id: delivery_id.clone(),
        wake_id: handoff.origin.wake_id.clone(),
        occurrence_id: handoff.origin.occurrence_id.clone(),
        covered_through_at: record.covered_through_at,
        state: delivery_state(state.wake_view()),
        failure_reason: state.wake_view().failure_reason(),
    }
}

pub(crate) fn cancel_outcome(report: DeliveryReport) -> CancelDeliveryOutcome {
    match report {
        DeliveryReport::NoDelivery => CancelDeliveryOutcome::NoDelivery,
        DeliveryReport::Pending => CancelDeliveryOutcome::StillPending,
        DeliveryReport::Dropped => CancelDeliveryOutcome::Dropped,
        DeliveryReport::InProgress => CancelDeliveryOutcome::HandoffInFlight,
        DeliveryReport::Uncertain => CancelDeliveryOutcome::PossiblyDelivered,
        DeliveryReport::Accepted => CancelDeliveryOutcome::AlreadyAccepted,
        DeliveryReport::NotDelivered => CancelDeliveryOutcome::NotDelivered,
        DeliveryReport::DiscardedPossiblyDelivered => {
            CancelDeliveryOutcome::DiscardedPossiblyDelivered
        }
    }
}
