#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Follows an exact provider turn across live events and retained replay.

use collaboration_contracts::{HubEvent, SessionEventAttachment, SessionEventHub};
use session_event_model::{InputId, SessionEvent, SessionState, TurnOutcome};
use std::collections::VecDeque;

pub struct TurnObservation<'hub> {
    hub: &'hub dyn SessionEventHub,
    session: message_board::SessionRef,
    epoch: u64,
    after: u64,
    replay: VecDeque<HubEvent>,
    receiver: tokio::sync::broadcast::Receiver<HubEvent>,
}

impl<'hub> TurnObservation<'hub> {
    pub fn new(
        hub: &'hub dyn SessionEventHub,
        session: message_board::SessionRef,
        events: SessionEventAttachment,
    ) -> Self {
        Self {
            hub,
            session,
            epoch: events.epoch,
            after: events.latest_issued_sequence,
            replay: VecDeque::new(),
            receiver: events.receiver,
        }
    }

    pub async fn started(&mut self, input: &InputId) -> Option<String> {
        self.next(|event| {
            if let SessionEvent::TurnStarted { turn_id, input_id } = event
                && input_id == input
            {
                return Some(turn_id.clone());
            }
            None
        })
        .await
    }

    pub async fn ended(&mut self, turn: &str) -> Option<TurnOutcome> {
        self.next(|event| terminal_event(event, turn)).await
    }

    async fn next<T>(&mut self, inspect: impl Fn(&SessionEvent) -> Option<T>) -> Option<T> {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            let event = match self.replay.pop_front() {
                Some(event) => event,
                None => match self.receiver.recv().await {
                    Ok(event) => event,
                    Err(RecvError::Lagged(_)) => {
                        let attached = self.hub.attach(self.session.clone()).await.ok()?;
                        if attached.epoch != self.epoch {
                            return None;
                        }
                        self.replay = attached.snapshot.into();
                        self.receiver = attached.receiver;
                        continue;
                    }
                    Err(RecvError::Closed) => return None,
                },
            };
            if matches!(event.event, SessionEvent::ResyncRequired { .. }) {
                return None;
            }
            if event.sequence <= self.after {
                continue;
            }
            self.after = event.sequence;
            if let Some(found) = inspect(&event.event) {
                return Some(found);
            }
            if matches!(
                event.event,
                SessionEvent::StateChanged {
                    state: SessionState::Closed | SessionState::Archived | SessionState::Unloaded
                }
            ) {
                return None;
            }
        }
    }
}

fn terminal_event(event: &SessionEvent, expected_turn: &str) -> Option<TurnOutcome> {
    if let SessionEvent::TurnEnded { turn_id, outcome } = event
        && turn_id == expected_turn
    {
        Some(outcome.clone())
    } else {
        None
    }
}
