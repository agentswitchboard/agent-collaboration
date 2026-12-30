#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Follows an exact provider turn across live events and retained replay.

use collaboration_contracts::{HubEvent, SessionEventAttachment, SessionEventHub};
use session_event_model::{InputId, SessionEvent, SessionState, TurnOutcome};
use std::collections::VecDeque;

const MAX_REATTACHES_WITHOUT_PROGRESS: u32 = 8;

pub struct TurnObservation<'hub> {
    hub: &'hub dyn SessionEventHub,
    session: message_board::SessionRef,
    epoch: u64,
    reattaches_without_progress: u32,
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
            reattaches_without_progress: 0,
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

    /// Only collect assistant messages inside the accepted turn, never thoughts or tool input.
    pub async fn ended_with_summary(
        &mut self,
        turn: &str,
    ) -> (
        Option<TurnOutcome>,
        workspace_model::s4b_schedule_wire::RunSummaryText,
    ) {
        use workspace_model::s4b_schedule_wire::RunSummaryText;
        let mut summary = RunSummaryText::from_turn("");
        let mut current = true;
        let result = self
            .next(|event| {
                if let SessionEvent::TurnStarted { turn_id, .. } = event {
                    current = turn_id == turn;
                }
                if current
                    && let SessionEvent::ItemStarted { item } | SessionEvent::ItemUpdated { item } =
                        event
                    && matches!(
                        item.kind,
                        session_event_model::SessionItemKind::AgentMessage
                    )
                    && let Some(text) = &item.text
                {
                    summary = RunSummaryText::from_turn(text);
                }
                terminal_event(event, turn)
            })
            .await;
        (result, summary)
    }

    pub async fn ended(&mut self, turn: &str) -> Option<TurnOutcome> {
        self.next(|event| terminal_event(event, turn)).await
    }

    async fn reattach(&mut self) -> Option<()> {
        self.reattaches_without_progress += 1;
        if self.reattaches_without_progress > MAX_REATTACHES_WITHOUT_PROGRESS {
            return None;
        }
        let attached = self.hub.attach(self.session.clone()).await.ok()?;
        if attached.epoch != self.epoch {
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

    async fn next<T>(&mut self, mut inspect: impl FnMut(&SessionEvent) -> Option<T>) -> Option<T> {
        use tokio::sync::broadcast::error::RecvError;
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
                self.reattach().await?;
                continue;
            }
            if event.sequence <= self.after {
                continue;
            }
            self.reattaches_without_progress = 0;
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
