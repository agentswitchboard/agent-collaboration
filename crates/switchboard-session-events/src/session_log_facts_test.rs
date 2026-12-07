use session_event_model::{InputId, SessionEvent, SessionState, TurnLostReason, TurnOutcome};
use switchboard_session_log::{SessionLogEventPayload, TurnEndOutcome};

use super::lasting_log_facts;
use crate::owner_inbox::HubPublicationFact;

fn started(turn: &str) -> SessionEvent {
    SessionEvent::TurnStarted {
        turn_id: turn.to_owned(),
        input_id: InputId::new("input").expect("input id"),
    }
}

#[test]
fn live_turn_facts_are_lasting_and_replays_and_metadata_are_not() {
    let facts = [
        HubPublicationFact::Event(started("turn-1")),
        HubPublicationFact::ReplayedEvent(started("turn-0")),
        HubPublicationFact::Event(SessionEvent::StateChanged {
            state: SessionState::Running,
        }),
        HubPublicationFact::ReplayBoundary,
        HubPublicationFact::PreviousTurnEnded {
            turn_id: "turn-1".to_owned(),
            outcome: TurnOutcome::Lost {
                reason: TurnLostReason::ProviderRetired,
            },
        },
    ];

    let lasting = lasting_log_facts(&facts);

    assert_eq!(
        lasting,
        [
            SessionLogEventPayload::TurnStarted {
                turn_id: "turn-1".parse().expect("turn id"),
            },
            SessionLogEventPayload::TurnEnded {
                turn_id: "turn-1".parse().expect("turn id"),
                outcome: TurnEndOutcome::Lost,
            },
        ]
    );
}
