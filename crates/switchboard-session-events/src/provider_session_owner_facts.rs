//! How the hub applies an owner batch's facts and an owner rebase to a session's history.

use collaboration_contracts::HubEvent;
use session_event_model::{SessionEvent, SessionState, SkillView};

use super::super::SessionHistory;
use super::{
    HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact, HubPublicationRefusal,
};

impl SessionHistory {
    pub(super) fn apply_owner_facts(
        &mut self,
        facts: Vec<HubPublicationFact>,
        observed_at_seconds: i64,
        observed_at_ms: u64,
    ) -> Result<(), HubPublicationRefusal> {
        // The retiring owner can finish publication after the saved state
        // arrives. Its durable events are installed separately by the inbox.
        if self.saved_inactive() {
            return Ok(());
        }
        // Validate projection against a disposable view, then apply all facts
        // while attach and any other publisher are excluded. A rejected batch
        // cannot expose a valid prefix to existing subscribers.
        let mut projected = Self::new(1);
        projected.state = self.state.clone();
        projected.settings = self.settings.clone();
        projected.pending.clone_from(&self.pending);
        projected.turn_running = self.turn_running;
        projected.next_sequence = self.next_sequence;
        projected.replay_epoch = self.replay_epoch;
        for fact in &facts {
            projected.validate_owner_fact(fact)?;
        }
        for fact in facts {
            match fact {
                HubPublicationFact::Event(event) | HubPublicationFact::ReplayedEvent(event) => {
                    self.commit_owner_event(event)?;
                }
                HubPublicationFact::Item(fact) | HubPublicationFact::ReplayedItem(fact) => self
                    .typed
                    .apply(fact, observed_at_ms)
                    .map_err(|_| HubPublicationRefusal::Projection)?,
                // Staged before the batch was saved; shown now that it is (R47).
                HubPublicationFact::StagedItems(staged) => self.typed.install(staged),
                HubPublicationFact::PreviousTurnEnded { turn_id, outcome } => {
                    self.retain_owner_event(SessionEvent::TurnEnded { turn_id, outcome })?;
                }
                HubPublicationFact::Skills(skills) => {
                    self.skill_view.send_replace(skills);
                }
                HubPublicationFact::ReplayBoundary
                | HubPublicationFact::PartialReplayBoundary
                | HubPublicationFact::HistoryUnavailable => {
                    self.reset_owner_history(true)?;
                }
                // Durable events are installed by the inbox against its coverage.
                HubPublicationFact::Durable(_) => {}
            }
        }
        self.inventory_metadata
            .observe_activity_at(observed_at_seconds);
        Ok(())
    }

    fn validate_owner_fact(
        &mut self,
        fact: &HubPublicationFact,
    ) -> Result<(), HubPublicationRefusal> {
        match fact {
            HubPublicationFact::Event(event) | HubPublicationFact::ReplayedEvent(event) => {
                self.project(event)
                    .map_err(|_| HubPublicationRefusal::Projection)?;
                self.advance_owner_sequence()?;
            }
            HubPublicationFact::PreviousTurnEnded { .. } => {
                self.advance_owner_sequence()?;
            }
            HubPublicationFact::ReplayBoundary
            | HubPublicationFact::PartialReplayBoundary
            | HubPublicationFact::HistoryUnavailable => {
                self.reset_owner_history(true)?;
            }
            HubPublicationFact::Skills(_)
            | HubPublicationFact::Item(_)
            | HubPublicationFact::ReplayedItem(_)
            | HubPublicationFact::StagedItems(_)
            | HubPublicationFact::Durable(_) => {}
        }
        Ok(())
    }

    fn advance_owner_sequence(&mut self) -> Result<u64, HubPublicationRefusal> {
        let sequence = self.next_sequence;
        self.next_sequence = sequence
            .checked_add(1)
            .ok_or(HubPublicationRefusal::Projection)?;
        Ok(sequence)
    }

    fn commit_owner_event(&mut self, event: SessionEvent) -> Result<(), HubPublicationRefusal> {
        self.project(&event)
            .map_err(|_| HubPublicationRefusal::Projection)?;
        self.retain_owner_event(event)
    }

    fn retain_owner_event(&mut self, event: SessionEvent) -> Result<(), HubPublicationRefusal> {
        let sequence = self.advance_owner_sequence()?;
        let item = HubEvent { sequence, event };
        match &item.event {
            SessionEvent::ItemStarted { item: snapshot }
            | SessionEvent::ItemUpdated { item: snapshot } => {
                self.items
                    .entry(snapshot.item_id.clone())
                    .or_default()
                    .latest = Some(item.clone());
            }
            SessionEvent::ItemCompleted { item_id } => {
                self.items.entry(item_id.clone()).or_default().completion = Some(item.clone());
            }
            _ => {
                self.events.insert(sequence, item.clone());
            }
        }
        let _no_subscribers = self.sender.send(item);
        Ok(())
    }

    pub(crate) fn reset_owner_history(
        &mut self,
        replace_history: bool,
    ) -> Result<(), HubPublicationRefusal> {
        self.reset_owner_history_with_turn(replace_history, None, false)
    }

    fn reset_owner_history_with_turn(
        &mut self,
        replace_history: bool,
        active_turn_id: Option<&str>,
        turn_running: bool,
    ) -> Result<(), HubPublicationRefusal> {
        let replay_epoch = self
            .replay_epoch
            .checked_add(1)
            .ok_or(HubPublicationRefusal::Projection)?;
        let _no_subscribers = self.sender.send(HubEvent {
            sequence: self.next_sequence,
            event: SessionEvent::ResyncRequired { replay_epoch },
        });
        self.sender = tokio::sync::broadcast::channel(self.subscriber_capacity).0;
        self.replay_epoch = replay_epoch;
        self.skill_view.send_replace(SkillView::Unknown);
        self.pending.clear();
        self.turn_running = false;
        if !self.saved_inactive() {
            self.state = SessionState::Unloaded;
        }
        self.settings = None;
        self.typed
            .reset_with_turn(replay_epoch, replace_history, active_turn_id, turn_running);
        if replace_history {
            self.open_approval_waits.clear();
            self.events.clear();
            self.items.clear();
            self.next_sequence = 1;
        }
        Ok(())
    }

    pub(super) fn rebase_owner_projection(
        &mut self,
        baseline: HubPublicationBaseline,
        displaced: bool,
    ) -> Result<(), HubPublicationRefusal> {
        if self.saved_inactive() {
            return Ok(());
        }
        let replace_history = displaced || baseline.history == HubHistoryAvailability::Unavailable;
        if !replace_history && self.next_sequence.checked_add(3).is_none() {
            return Err(HubPublicationRefusal::Projection);
        }
        self.reset_owner_history_with_turn(
            replace_history,
            baseline.active_turn_id.as_deref(),
            baseline.turn_running,
        )?;
        self.turn_running = baseline.turn_running;
        if let Some(capabilities) = baseline.capabilities {
            self.commit_owner_event(SessionEvent::CapabilitiesChanged { capabilities })?;
        }
        if let Some(settings) = baseline.settings {
            self.commit_owner_event(SessionEvent::SettingsChanged { settings })?;
        }
        self.commit_owner_event(SessionEvent::StateChanged {
            state: baseline.state,
        })?;
        self.skill_view.send_replace(baseline.skills);
        Ok(())
    }
}

/// How long a caller waits on the hub's injected clock for the local projection to confirm
/// settings the provider already applied (e.g., while queued behind an earlier durable save).
/// Owned here rather than in the Host wiring layer (R004).
pub const SETTINGS_SYNC_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

impl super::super::ProviderSessionEventHub {
    /// Waits up to [`SETTINGS_SYNC_WAIT`] on the hub's injected clock for `session`'s hub
    /// projection to confirm `expected` settings.
    pub async fn wait_for_applied_settings(
        &self,
        session: &message_board::SessionRef,
        expected: &session_event_model::SessionSettings,
    ) -> bool {
        self.wait_for_settings(session, expected, SETTINGS_SYNC_WAIT)
            .await
    }

    /// Waits until `session`'s hub projection holds `expected` settings (e.g. when a confirmed
    /// setting update is queued behind an earlier durable session-log save), bounded by `wait`
    /// on the hub's injected clock.
    pub async fn wait_for_settings(
        &self,
        session: &message_board::SessionRef,
        expected: &session_event_model::SessionSettings,
        wait: std::time::Duration,
    ) -> bool {
        let deadline = self.clock.monotonic_now().after(wait);
        router_clock::timeout_at(self.clock.as_ref(), deadline, async {
            loop {
                let history = self.histories.lock().await.get(session).cloned();
                let Some(history) = history else {
                    return false;
                };
                let mut receiver = {
                    let history = history.lock().await;
                    if history.settings.as_ref() == Some(expected) {
                        return true;
                    }
                    if matches!(
                        history.state,
                        SessionState::Closed | SessionState::Archived | SessionState::Unloaded
                    ) {
                        return false;
                    }
                    history.sender.subscribe()
                };
                loop {
                    match receiver.recv().await {
                        Ok(HubEvent {
                            event: SessionEvent::SettingsChanged { settings },
                            ..
                        }) if &settings == expected => return true,
                        Ok(HubEvent {
                            event:
                                SessionEvent::StateChanged {
                                    state:
                                        SessionState::Closed
                                        | SessionState::Archived
                                        | SessionState::Unloaded,
                                },
                            ..
                        }) => return false,
                        Ok(HubEvent {
                            event: SessionEvent::ResyncRequired { .. },
                            ..
                        })
                        | Err(tokio::sync::broadcast::error::RecvError::Lagged(_))
                        | Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        Ok(_) => {}
                    }
                }
            }
        })
        .await
        .unwrap_or(false)
    }
}
