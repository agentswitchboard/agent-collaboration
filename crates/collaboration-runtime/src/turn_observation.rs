#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Follows an exact provider turn across live events and retained replay.

use collaboration_contracts::{HubEvent, SessionEventAttachment, SessionEventHub};
use session_event_model::{InputId, SessionEvent, SessionState, TurnOutcome};
use std::collections::VecDeque;

const MAX_EPOCH_REATTACHES: u32 = 8;

pub struct TurnObservation<'hub> {
    hub: &'hub dyn SessionEventHub,
    session: message_board::SessionRef,
    epoch: u64,
    epoch_reattaches: u32,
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
            epoch_reattaches: 0,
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

    async fn reattach(&mut self) -> Option<()> {
        let attached = self.hub.attach(self.session.clone()).await.ok()?;
        if attached.epoch != self.epoch {
            self.epoch_reattaches += 1;
            if self.epoch_reattaches > MAX_EPOCH_REATTACHES {
                return None;
            }
            self.epoch = attached.epoch;
            self.after = 0;
        }
        self.replay = attached
            .snapshot
            .into_iter()
            .filter(|event| {
                event.sequence > self.after
                    && !matches!(event.event, SessionEvent::ResyncRequired { .. })
            })
            .collect();
        self.receiver = attached.receiver;
        if self.replay.is_empty()
            && self.receiver.is_empty()
            && (self.receiver.is_closed()
                || matches!(
                    self.hub.state(self.session.clone()).await.ok()?,
                    SessionState::Closed | SessionState::Archived | SessionState::Unloaded
                ) && self.receiver.is_empty())
        {
            return None;
        }
        Some(())
    }

    async fn next<T>(&mut self, inspect: impl Fn(&SessionEvent) -> Option<T>) -> Option<T> {
        use tokio::sync::broadcast::error::RecvError;
        let mut resyncs_without_progress = 0;
        loop {
            let event = match self.replay.pop_front() {
                Some(event) => event,
                None => match self.receiver.recv().await {
                    Ok(event) => event,
                    Err(RecvError::Lagged(_) | RecvError::Closed) => {
                        self.reattach().await?;
                        continue;
                    }
                },
            };
            if matches!(event.event, SessionEvent::ResyncRequired { .. }) {
                resyncs_without_progress += 1;
                if resyncs_without_progress > MAX_EPOCH_REATTACHES {
                    return None;
                }
                self.reattach().await?;
                continue;
            }
            if event.sequence <= self.after {
                continue;
            }
            resyncs_without_progress = 0;
            self.epoch_reattaches = 0;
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

#[cfg(test)]
#[path = "turn_observation_test.rs"]
mod tests;
