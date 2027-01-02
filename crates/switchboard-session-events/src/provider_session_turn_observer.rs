//! Tells one observer each committed live turn fact (`TurnStarted`, `InputAccepted`,
//! `TurnEnded`, `PreviousTurnEnded`) in owner order, after lasting facts are saved to
//! the session log. Replayed history is ignored; the observer never waits (T-0286).

use super::ProviderSessionEventHub;
use crate::owner_inbox::HubPublicationFact;
use message_board::SessionRef;
use session_event_model::{InputId, SessionEvent, TurnOutcome};
use std::sync::Arc;
use switchboard_session_log::{SessionLogEventPayload, StoredSessionLogEvent};

/// One ordered live turn fact observed after its batch's session-log save.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ObservedTurnFact {
    TurnStarted {
        turn_id: String,
        input_id: InputId,
        started_at_ms: i64,
    },
    InputAccepted {
        turn_id: String,
        input_id: InputId,
    },
    TurnEnded {
        turn_id: String,
        outcome: TurnOutcome,
        at_ms: i64,
    },
    PreviousTurnEnded {
        turn_id: String,
        outcome: TurnOutcome,
        at_ms: i64,
    },
}

/// Non-blocking observer of live turn facts after session-log save.
pub trait SessionTurnFactObserver: Send + Sync + 'static {
    fn observe_turn_fact(&self, session: &SessionRef, fact: ObservedTurnFact);
}

impl ProviderSessionEventHub {
    /// Installs the hub's one turn-fact observer. False when one is already installed.
    pub fn install_turn_fact_observer(&self, observer: Arc<dyn SessionTurnFactObserver>) -> bool {
        self.turn_fact_observer.set(observer).is_ok()
    }

    /// Emits each live turn fact in `facts`, in order, to the installed observer.
    /// Replayed history is never emitted.
    pub(crate) fn tell_turn_facts(
        &self,
        session: &SessionRef,
        facts: &[HubPublicationFact],
        durable: Option<&[StoredSessionLogEvent]>,
    ) {
        self.quota_turns
            .observe(crate::session_log_key(session), facts);
        let Some(observer) = self.turn_fact_observer.get() else {
            return;
        };
        let fallback_ms = self.clock.utc_now().timestamp_millis();
        for fact in facts {
            let observed = match fact {
                HubPublicationFact::Event(SessionEvent::TurnStarted { turn_id, input_id }) => {
                    let started_at_ms =
                        durable_turn_start_ms(durable, turn_id).unwrap_or(fallback_ms);
                    ObservedTurnFact::TurnStarted {
                        turn_id: turn_id.clone(),
                        input_id: input_id.clone(),
                        started_at_ms,
                    }
                }
                HubPublicationFact::Event(SessionEvent::InputAccepted { turn_id, input_id }) => {
                    ObservedTurnFact::InputAccepted {
                        turn_id: turn_id.clone(),
                        input_id: input_id.clone(),
                    }
                }
                HubPublicationFact::Event(SessionEvent::TurnEnded { turn_id, outcome }) => {
                    let at_ms = durable_turn_end_ms(durable, turn_id).unwrap_or(fallback_ms);
                    ObservedTurnFact::TurnEnded {
                        turn_id: turn_id.clone(),
                        outcome: outcome.clone(),
                        at_ms,
                    }
                }
                HubPublicationFact::PreviousTurnEnded { turn_id, outcome } => {
                    let at_ms = durable_turn_end_ms(durable, turn_id).unwrap_or(fallback_ms);
                    ObservedTurnFact::PreviousTurnEnded {
                        turn_id: turn_id.clone(),
                        outcome: outcome.clone(),
                        at_ms,
                    }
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
                | HubPublicationFact::Durable(_) => continue,
            };
            observer.observe_turn_fact(session, observed);
        }
    }
}

fn durable_turn_start_ms(durable: Option<&[StoredSessionLogEvent]>, turn_id: &str) -> Option<i64> {
    let event = durable?.iter().find(|event| {
        matches!(
            &event.record.payload,
            SessionLogEventPayload::TurnStarted { turn_id: saved } if saved.as_str() == turn_id
        )
    })?;
    uuid_v7_millis(event.event_id.as_str())
}

fn durable_turn_end_ms(durable: Option<&[StoredSessionLogEvent]>, turn_id: &str) -> Option<i64> {
    let event = durable?.iter().find(|event| {
        matches!(
            &event.record.payload,
            SessionLogEventPayload::TurnEnded { turn_id: saved, .. } if saved.as_str() == turn_id
        )
    })?;
    uuid_v7_millis(event.event_id.as_str())
}

fn uuid_v7_millis(event_id: &str) -> Option<i64> {
    let parsed = uuid::Uuid::try_parse(event_id).ok()?;
    let timestamp = parsed.get_timestamp()?;
    let (secs, nanos) = timestamp.to_unix();
    let millis = secs
        .checked_mul(1_000)?
        .checked_add(u64::from(nanos / 1_000_000))?;
    i64::try_from(millis).ok()
}
