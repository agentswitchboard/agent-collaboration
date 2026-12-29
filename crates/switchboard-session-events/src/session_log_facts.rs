//! Which of an owner batch's turn facts are lasting facts the session log saves (R34).
//!
//! The owner's live turn starts and ends are saved here. Typed items are saved by the item
//! adapter (`provider_session_item_log_adapter`, DEL-12) from the items the durable publisher
//! staged, interleaved with these in the batch's order; the owner's legacy item snapshots are
//! not saved.
//! Replayed history is not new: a load's replay is reconciled by the refill (R40), never saved
//! again as live facts. Approval waits are saved by custody.

use session_event_model::{SessionEvent, TurnLostReason, TurnOutcome};
use switchboard_session_log::{SessionLogEventPayload, TurnEndOutcome};
use switchboard_session_payloads::TurnId;

use super::HubPublicationFact;

/// The lasting turn facts in `facts`, in order.
#[must_use]
pub fn lasting_log_facts(facts: &[HubPublicationFact]) -> Vec<SessionLogEventPayload> {
    facts.iter().filter_map(lasting_log_fact).collect()
}

/// The lasting turn fact `fact` is, if it is one.
pub(crate) fn lasting_log_fact(fact: &HubPublicationFact) -> Option<SessionLogEventPayload> {
    match fact {
        HubPublicationFact::Event(SessionEvent::TurnStarted { turn_id, .. }) => {
            turn(turn_id).map(|turn_id| SessionLogEventPayload::TurnStarted { turn_id })
        }
        HubPublicationFact::Event(SessionEvent::TurnEnded { turn_id, outcome })
        | HubPublicationFact::PreviousTurnEnded { turn_id, outcome } => {
            turn(turn_id).map(|turn_id| SessionLogEventPayload::TurnEnded {
                turn_id,
                outcome: turn_end(outcome),
            })
        }
        HubPublicationFact::Event(_)
        | HubPublicationFact::ReplayedEvent(_)
        | HubPublicationFact::Item(_)
        | HubPublicationFact::ReplayedItem(_)
        | HubPublicationFact::StagedItems(_)
        | HubPublicationFact::Skills(_)
        | HubPublicationFact::ReplayBoundary
        | HubPublicationFact::PartialReplayBoundary
        | HubPublicationFact::HistoryUnavailable
        | HubPublicationFact::Durable(_) => None,
    }
}

fn turn(turn_id: &str) -> Option<TurnId> {
    let parsed = turn_id.parse().ok();
    if parsed.is_none() {
        tracing::warn!("an owner turn id could not be saved to the session log");
    }
    parsed
}

const fn turn_end(outcome: &TurnOutcome) -> TurnEndOutcome {
    match outcome {
        TurnOutcome::Ended { .. } => TurnEndOutcome::Ended,
        TurnOutcome::Lost {
            reason:
                TurnLostReason::EndNotObservable
                | TurnLostReason::ProviderRetired
                | TurnLostReason::ProviderTurnFailed,
        } => TurnEndOutcome::Lost,
    }
}

#[cfg(test)]
#[path = "session_log_facts_test.rs"]
mod tests;
