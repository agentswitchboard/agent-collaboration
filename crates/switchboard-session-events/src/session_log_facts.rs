//! Which of an owner batch's facts are lasting facts the session log saves (R34).
//!
//! In M3 the owner's live turn facts are saved here. Items are saved through the log's item
//! seam from DEL-11's typed items (DEL-12's adapter feeds it); the owner's legacy item
//! snapshots are not saved. Replayed history is not new: a load's replay is reconciled by the
//! refill (R40), never saved again as live facts. Approval waits are saved by custody.

use session_event_model::{SessionEvent, TurnLostReason, TurnOutcome};
use switchboard_session_log::{SessionLogEventPayload, TurnEndOutcome};
use switchboard_session_payloads::TurnId;

use crate::owner_inbox::HubPublicationFact;

/// The lasting log facts in `facts`, in order.
#[must_use]
pub fn lasting_log_facts(facts: &[HubPublicationFact]) -> Vec<SessionLogEventPayload> {
    facts
        .iter()
        .filter_map(|fact| match fact {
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
            | HubPublicationFact::Skills(_)
            | HubPublicationFact::ReplayBoundary
            | HubPublicationFact::HistoryUnavailable
            | HubPublicationFact::Durable(_) => None,
        })
        .collect()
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
