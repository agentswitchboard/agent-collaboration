//! In-memory event order and attach replay for Router-owned provider Sessions.

use std::{collections::BTreeMap, sync::Arc};

use message_board::SessionRef;
use router_clock::RuntimeClock;
use session_event_model::{
    PendingInteraction, PendingInteractions, SessionEvent, SessionSettings, SessionState,
    TurnLostReason, TurnOutcome,
};
use tokio::sync::{Mutex, broadcast, watch};

use collaboration_contracts::HubEvent;

use collaboration_contracts::SessionEventHubError;
#[path = "provider_session_live_reads.rs"]
mod live_reads;
pub use live_reads::{LiveSessionOverlay, SessionRegistrationScopeLookup, TypedItemsFollowPort};

#[path = "provider_session_inventory_metadata.rs"]
mod inventory_metadata;
use inventory_metadata::SessionInventoryMetadata;

#[path = "provider_session_event_hub_inbox.rs"]
pub mod owner_inbox;

#[path = "provider_session_title_observer.rs"]
mod title_observer;
pub use title_observer::SessionTitleObserver;
mod quota_turns;
#[path = "provider_session_turn_observer.rs"]
mod turn_observer;
pub use turn_observer::{ObservedTurnFact, SessionTurnFactObserver};
#[path = "provider_session_usage_observer.rs"]
mod usage_observer;
pub use usage_observer::SessionUsageObserver;

#[path = "provider_session_router_user_message.rs"]
mod router_user_message;
pub use router_user_message::{PlacedRouterUserMessage, RouterUserMessage};

#[path = "provider_session_typed_items.rs"]
mod typed_items;
use typed_items::TypedItemView;
pub use typed_items::{
    ITEM_LIMIT_BYTES, TypedItemChange, TypedItemsAttachment, TypedItemsSnapshot, item_within_limit,
};

pub struct ProviderSessionEventHub {
    clock: Arc<dyn RuntimeClock>,
    registration_lookup: Arc<dyn SessionRegistrationScopeLookup>,
    histories: Mutex<BTreeMap<SessionRef, Arc<Mutex<SessionHistory>>>>,
    owner_inboxes: std::sync::Mutex<BTreeMap<SessionRef, owner_inbox::HubSessionInbox>>,
    subscriber_capacity: usize,
    title_observer: std::sync::OnceLock<Arc<dyn SessionTitleObserver>>,
    turn_fact_observer: std::sync::OnceLock<Arc<dyn SessionTurnFactObserver>>,
    usage_observer: std::sync::OnceLock<Arc<dyn SessionUsageObserver>>,
    quota_turns: quota_turns::QuotaTurns,
    /// The Router's one session-log writer. Startup composition always attaches it; a hub
    /// built without one serves only tests of the in-memory hub, and saves nothing.
    session_log: Option<Arc<crate::SessionLogWriter>>,
}

struct SessionHistory {
    skill_view: watch::Sender<session_event_model::SkillView>,
    replay_epoch: u64,
    next_sequence: u64,
    events: BTreeMap<u64, HubEvent>,
    items: BTreeMap<String, RetainedItem>,
    /// Typed items at their fixed places, beside the chronological history (D11).
    typed: TypedItemView,
    sender: broadcast::Sender<HubEvent>,
    subscriber_capacity: usize,
    state: SessionState,
    settings: Option<SessionSettings>,
    open_approval_waits: std::collections::BTreeSet<String>,
    pending: BTreeMap<String, PendingInteraction>,
    turn_running: bool,
    inventory_metadata: SessionInventoryMetadata,
    /// The session log's confirmed events at their durable numbers. Owned by the inbox's
    /// durable coverage; no projection reset clears it.
    durable_events: BTreeMap<u64, switchboard_session_log::StoredSessionLogEvent>,
}

#[derive(Default)]
struct RetainedItem {
    latest: Option<HubEvent>,
    completion: Option<HubEvent>,
}

#[derive(Debug)]
enum HubProjectionDiagnostic {
    PendingAtTurnEnd,
    DuplicateInteraction,
    UnknownInteractionResolution,
    PendingStateConflict,
    EmptyRequiresAction,
    UnexpectedResyncEvent,
}

impl SessionHistory {
    fn saved_inactive(&self) -> bool {
        matches!(self.state, SessionState::Closed | SessionState::Archived)
    }

    fn new(subscriber_capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(subscriber_capacity);
        Self {
            skill_view: watch::channel(session_event_model::SkillView::Unknown).0,
            replay_epoch: 0,
            next_sequence: 1,
            events: BTreeMap::new(),
            items: BTreeMap::new(),
            typed: TypedItemView::new(subscriber_capacity),
            sender,
            subscriber_capacity,
            state: SessionState::Unloaded,
            settings: None,
            open_approval_waits: Default::default(),
            pending: BTreeMap::new(),
            turn_running: false,
            inventory_metadata: SessionInventoryMetadata::default(),
            durable_events: BTreeMap::new(),
        }
    }

    fn snapshot(&self) -> Vec<HubEvent> {
        let mut snapshot = self.events.values().cloned().collect::<Vec<_>>();
        for retained in self.items.values() {
            snapshot.extend(retained.latest.iter().cloned());
            snapshot.extend(retained.completion.iter().cloned());
        }
        snapshot.sort_by_key(|event| event.sequence);
        snapshot
    }

    fn project(&mut self, event: &SessionEvent) -> Result<(), HubProjectionDiagnostic> {
        if let SessionEvent::ItemStarted { item } | SessionEvent::ItemUpdated { item } = event {
            self.inventory_metadata.observe_item(item);
        }
        self.typed.observe_event(event);
        match event {
            SessionEvent::TurnStarted { .. } => {
                self.turn_running = true;
                self.state = if self.pending.is_empty() {
                    SessionState::Running
                } else {
                    self.requires_action_state()?
                };
            }
            SessionEvent::TurnEnded { outcome, .. } => {
                self.open_approval_waits.clear();
                if !self.pending.is_empty() {
                    return Err(HubProjectionDiagnostic::PendingAtTurnEnd);
                }
                self.turn_running = false;
                self.state = match outcome {
                    TurnOutcome::Ended { .. } => SessionState::Idle,
                    TurnOutcome::Lost {
                        reason: TurnLostReason::EndNotObservable,
                    } => SessionState::Idle,
                    TurnOutcome::Lost { .. } => SessionState::Unloaded,
                };
            }
            SessionEvent::InteractionRequested { interaction } => {
                if self.pending.contains_key(interaction.request_id()) {
                    return Err(HubProjectionDiagnostic::DuplicateInteraction);
                }
                self.pending
                    .insert(interaction.request_id().to_owned(), interaction.clone());
                self.state = self.requires_action_state()?;
            }
            SessionEvent::InteractionResolved { request_id } => {
                if self.pending.remove(request_id).is_none() {
                    return Err(HubProjectionDiagnostic::UnknownInteractionResolution);
                }
                self.state = if self.pending.is_empty() {
                    if self.turn_running {
                        SessionState::Running
                    } else {
                        SessionState::Idle
                    }
                } else {
                    self.requires_action_state()?
                };
            }
            SessionEvent::StateChanged { state } => {
                self.clear_inactive_waits(state);
                if matches!(state, SessionState::Closed | SessionState::Archived) {
                    self.pending.clear();
                    self.settings = None;
                } else if let SessionState::RequiresAction { pending } = state {
                    let advertised: BTreeMap<String, PendingInteraction> = pending
                        .iter()
                        .map(|interaction| {
                            (interaction.request_id().to_owned(), interaction.clone())
                        })
                        .collect();
                    if !self.pending.is_empty() && self.pending != advertised {
                        return Err(HubProjectionDiagnostic::PendingStateConflict);
                    }
                    self.pending = advertised;
                } else if !self.pending.is_empty() {
                    return Err(HubProjectionDiagnostic::PendingStateConflict);
                }
                self.state = state.clone();
                if matches!(
                    state,
                    SessionState::Unloaded | SessionState::Closed | SessionState::Archived
                ) {
                    self.skill_view
                        .send_replace(session_event_model::SkillView::Unknown);
                }
                match state {
                    SessionState::Running => self.turn_running = true,
                    SessionState::RequiresAction { .. } => {}
                    _ => self.turn_running = false,
                }
            }
            SessionEvent::InputAccepted { .. }
            | SessionEvent::ItemStarted { .. }
            | SessionEvent::ItemUpdated { .. }
            | SessionEvent::ItemCompleted { .. }
            | SessionEvent::AccountStateChanged { .. }
            | SessionEvent::CapabilitiesChanged { .. } => {}
            SessionEvent::SettingsChanged { settings } => {
                self.settings = Some(settings.clone());
            }
            SessionEvent::ResyncRequired { .. } => {
                return Err(HubProjectionDiagnostic::UnexpectedResyncEvent);
            }
        }
        Ok(())
    }

    fn requires_action_state(&self) -> Result<SessionState, HubProjectionDiagnostic> {
        let pending = PendingInteractions::new(self.pending.values().cloned().collect())
            .ok_or(HubProjectionDiagnostic::EmptyRequiresAction)?;
        Ok(SessionState::RequiresAction { pending })
    }

    fn reset_after_projection_rejection(&mut self) -> HubEvent {
        let replay_epoch = self.replay_epoch.wrapping_add(1);
        let control = HubEvent {
            sequence: self.next_sequence,
            event: SessionEvent::ResyncRequired { replay_epoch },
        };
        let _ = self.sender.send(control.clone());
        let (sender, _) = broadcast::channel(self.subscriber_capacity);
        self.sender = sender;
        self.events.clear();
        self.items.clear();
        self.typed.reset(replay_epoch, true);
        self.pending.clear();
        self.open_approval_waits.clear();
        self.turn_running = false;
        self.state = SessionState::Unloaded;
        self.settings = None;
        self.next_sequence = 1;
        self.replay_epoch = replay_epoch;
        control
    }
}

impl ProviderSessionEventHub {
    pub async fn publish_skill_view(
        &self,
        session: SessionRef,
        view: session_event_model::SkillView,
    ) -> Result<(), SessionEventHubError> {
        let history = self
            .histories
            .lock()
            .await
            .entry(session)
            .or_insert_with(|| Arc::new(Mutex::new(SessionHistory::new(self.subscriber_capacity))))
            .clone();
        let history = history.lock().await;
        if history.saved_inactive() {
            return Err(SessionEventHubError::Unavailable);
        }
        history.skill_view.send_if_modified(|current| {
            if *current == view {
                false
            } else {
                *current = view;
                true
            }
        });
        Ok(())
    }
    #[must_use]
    pub fn new(
        clock: Arc<dyn RuntimeClock>,
        registration_lookup: Arc<dyn SessionRegistrationScopeLookup>,
    ) -> Self {
        Self::with_capacity(clock, registration_lookup, 256)
    }

    #[must_use]
    pub fn with_capacity(
        clock: Arc<dyn RuntimeClock>,
        registration_lookup: Arc<dyn SessionRegistrationScopeLookup>,
        subscriber_capacity: usize,
    ) -> Self {
        Self {
            registration_lookup,
            clock,
            histories: Mutex::new(BTreeMap::new()),
            owner_inboxes: std::sync::Mutex::default(),
            subscriber_capacity: subscriber_capacity.max(1),
            title_observer: std::sync::OnceLock::new(),
            turn_fact_observer: std::sync::OnceLock::new(),
            usage_observer: std::sync::OnceLock::new(),
            quota_turns: Default::default(),
            session_log: None,
        }
    }

    /// Attaches the Router's one session-log writer; every owner batch is forced into it
    /// before readers see it.
    #[must_use]
    pub fn with_session_log(mut self, writer: Arc<crate::SessionLogWriter>) -> Self {
        self.session_log = Some(writer);
        self
    }

    #[must_use]
    pub fn session_log(&self) -> Option<&Arc<crate::SessionLogWriter>> {
        self.session_log.as_ref()
    }

    /// Repair a registered session that predates header creation at registration.
    pub async fn ensure_registered_session_header(&self, session: &SessionRef) {
        let Some(writer) = self.session_log() else {
            return;
        };
        let Some((central_session_id, workspace_id)) = self.registered_workspace(session).await
        else {
            return;
        };
        let binding = switchboard_session_log::SessionRegistrationBinding {
            central_session_id,
            workspace_id: Some(workspace_id),
        };
        if let Err(error) = writer
            .ensure_registered_session(&crate::session_log_input(session), &binding)
            .await
        {
            tracing::warn!(?error, session_id = %session.session_id.as_str(), "could not restore session log header");
        }
    }

    /// Central's registration of a session, if it has one: its portable id and workspace.
    pub async fn registered_workspace(
        &self,
        session: &SessionRef,
    ) -> Option<(workspace_ids::CentralSessionId, workspace_ids::WorkspaceId)> {
        let session_id =
            workspace_ids::SessionId::try_from(session.session_id.as_str().to_owned()).ok()?;
        self.registration_lookup
            .lookup_registered_scope(&session_id)
            .await
    }

    /// Test support: holds `session`'s history lock until the returned guard
    /// drops, as a slow publication for that session would (M5 scenarios).
    #[cfg(any(test, feature = "test-support"))]
    pub async fn hold_history_for_test(&self, session: SessionRef) -> HeldSessionHistory {
        let history = self
            .histories
            .lock()
            .await
            .entry(session)
            .or_insert_with(|| Arc::new(Mutex::new(SessionHistory::new(self.subscriber_capacity))))
            .clone();
        HeldSessionHistory {
            _held: history.lock_owned().await,
        }
    }

    /// Publish the committed mirror's state after Close, Archive, or explicit Reopen.
    pub async fn publish_saved_state(
        &self,
        target: &collaboration_protocol::SessionRef,
        state: SessionState,
    ) -> Result<(), SessionEventHubError> {
        if !matches!(
            state,
            SessionState::Unloaded | SessionState::Closed | SessionState::Archived
        ) {
            return Err(SessionEventHubError::Unavailable);
        }
        let session = collaboration_protocol::ProviderIdentity::session_to_board(target)
            .map_err(|_| SessionEventHubError::Unavailable)?;
        if state == SessionState::Closed {
            let inbox = self
                .owner_inboxes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&session)
                .cloned();
            if let Some(inbox) = inbox {
                // Neither the directory nor the history may be locked while
                // the retiring turn is making its final reader offer.
                inbox.wait_for_settlements().await;
            }
        }
        let history = self.prepare_history(session.clone()).await;
        let mut history = history.lock().await;
        if history.saved_inactive() && history.state == state {
            return Ok(());
        }
        if history.state == SessionState::Archived && state != SessionState::Archived {
            return Err(SessionEventHubError::Unavailable);
        }
        self.publish_locked(&session, &mut history, SessionEvent::StateChanged { state })
            .map(|_| ())
    }

    pub async fn publish_account_change(
        &self,
        key: &switchboard_session_log::SessionLogKey,
        payload: switchboard_session_payloads::session_account::AccountStateChangedPayload,
    ) -> Result<HubEvent, SessionEventHubError> {
        let (service, endpoint, session) =
            key.hub_session().ok_or(SessionEventHubError::Unavailable)?;
        let session = SessionRef {
            endpoint: message_board::SessionEndpointRef {
                service_id: service
                    .to_owned()
                    .try_into()
                    .map_err(|_| SessionEventHubError::Unavailable)?,
                endpoint_id: endpoint
                    .to_owned()
                    .try_into()
                    .map_err(|_| SessionEventHubError::Unavailable)?,
            },
            session_id: session
                .to_owned()
                .try_into()
                .map_err(|_| SessionEventHubError::Unavailable)?,
        };
        self.publish(
            session,
            SessionEvent::AccountStateChanged {
                payload: Box::new(payload),
            },
        )
        .await
    }

    /// Publishing and attach share the lock for this Session only.
    pub async fn publish(
        &self,
        session: SessionRef,
        event: SessionEvent,
    ) -> Result<HubEvent, SessionEventHubError> {
        let history = self.prepare_history(session.clone()).await;
        let mut history = history.lock().await;
        if history.saved_inactive() {
            return Err(SessionEventHubError::Unavailable);
        }
        let published = self.publish_locked(&session, &mut history, event)?;
        self.quota_turns.observe(
            crate::session_log_key(&session),
            &[owner_inbox::HubPublicationFact::Event(
                published.event.clone(),
            )],
        );
        Ok(published)
    }

    fn publish_locked(
        &self,
        session: &SessionRef,
        history: &mut SessionHistory,
        event: SessionEvent,
    ) -> Result<HubEvent, SessionEventHubError> {
        history
            .inventory_metadata
            .observe_activity_at(self.clock.utc_now().timestamp());
        let sequence = history.next_sequence;
        let next_sequence = sequence
            .checked_add(1)
            .ok_or(SessionEventHubError::Unavailable)?;
        let projected = history.project(&event);
        // The inventory keeps a title even from an event the projection rejects.
        self.tell_title_change(session, history);
        self.tell_usage(session, history);
        if let Err(projection_failure) = projected {
            tracing::warn!(
                ?session,
                ?projection_failure,
                "provider Session hub projection rejected; Session history reset"
            );
            return Ok(history.reset_after_projection_rejection());
        }
        history.next_sequence = next_sequence;
        let item = HubEvent { sequence, event };
        match &item.event {
            SessionEvent::ItemStarted { item: snapshot }
            | SessionEvent::ItemUpdated { item: snapshot } => {
                history
                    .items
                    .entry(snapshot.item_id.clone())
                    .or_default()
                    .latest = Some(item.clone());
            }
            SessionEvent::ItemCompleted { item_id } => {
                history.items.entry(item_id.clone()).or_default().completion = Some(item.clone());
            }
            _ => {
                history.events.insert(sequence, item.clone());
            }
        }
        let _ = history.sender.send(item.clone());
        if matches!(
            &item.event,
            SessionEvent::StateChanged {
                state: SessionState::Unloaded | SessionState::Closed | SessionState::Archived
            }
        ) || matches!(&item.event, SessionEvent::TurnEnded { .. })
            && history.state == SessionState::Unloaded
        {
            let replay_epoch = history
                .replay_epoch
                .checked_add(1)
                .ok_or(SessionEventHubError::Unavailable)?;
            let _ = history.sender.send(HubEvent {
                sequence: history.next_sequence,
                event: SessionEvent::ResyncRequired { replay_epoch },
            });
            let (sender, _) = broadcast::channel(self.subscriber_capacity);
            history.sender = sender;
            // A lagged prompt reattaches in the new epoch. Carry only the
            // last turn's actual result followed by Closed, never a live
            // projection, prompt content or a synthesized cancellation.
            let terminal = if history.state == SessionState::Closed {
                history
                    .events
                    .values()
                    .rev()
                    .find_map(|entry| match &entry.event {
                        SessionEvent::TurnEnded { .. } => Some(entry.event.clone()),
                        _ => None,
                    })
            } else {
                None
            };
            history.events.clear();
            history.items.clear();
            history.typed.reset(replay_epoch, true);
            history.next_sequence = 1;
            history.replay_epoch = replay_epoch;
            if let Some(terminal) = terminal {
                for event in [terminal, item.event.clone()] {
                    let sequence = history.next_sequence;
                    history
                        .events
                        .insert(sequence, HubEvent { sequence, event });
                    history.next_sequence += 1;
                }
            }
        }
        Ok(item)
    }

    /// The session log's confirmed events this hub holds for `session`, in durable order.
    /// Each was confirmed by its forced save before it was installed (R47).
    pub async fn durable_events(
        &self,
        session: &SessionRef,
    ) -> Vec<switchboard_session_log::StoredSessionLogEvent> {
        let history = self.histories.lock().await.get(session).cloned();
        match history {
            Some(history) => history
                .lock()
                .await
                .durable_events
                .values()
                .cloned()
                .collect(),
            None => Vec::new(),
        }
    }

    /// Start a fresh agent history replay after provider loss or explicit reopen. Old subscribers
    /// receive a control event and must attach again to the new epoch.
    pub async fn begin_history_replay(
        &self,
        session: SessionRef,
    ) -> Result<u64, SessionEventHubError> {
        let history = self
            .histories
            .lock()
            .await
            .entry(session)
            .or_insert_with(|| Arc::new(Mutex::new(SessionHistory::new(self.subscriber_capacity))))
            .clone();
        let mut history = history.lock().await;
        if history.state != SessionState::Unloaded {
            return Err(SessionEventHubError::Unavailable);
        }
        history
            .skill_view
            .send_replace(session_event_model::SkillView::Unknown);
        let replay_epoch = history
            .replay_epoch
            .checked_add(1)
            .ok_or(SessionEventHubError::Unavailable)?;
        let _ = history.sender.send(HubEvent {
            sequence: history.next_sequence,
            event: SessionEvent::ResyncRequired { replay_epoch },
        });
        let (sender, _) = broadcast::channel(self.subscriber_capacity);
        history.sender = sender;
        history.events.clear();
        history.items.clear();
        history.typed.reset(replay_epoch, true);
        history.pending.clear();
        history.open_approval_waits.clear();
        history.turn_running = false;
        history.state = SessionState::Unloaded;
        history.settings = None;
        history.next_sequence = 1;
        history.replay_epoch = replay_epoch;
        Ok(replay_epoch)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum HubReceiveError {
    #[error("resyncRequired")]
    ResyncRequired,
}

/// Test support: one session's history lock, held until dropped.
#[cfg(any(test, feature = "test-support"))]
pub struct HeldSessionHistory {
    _held: tokio::sync::OwnedMutexGuard<SessionHistory>,
}

pub async fn receive_hub_event(
    receiver: &mut broadcast::Receiver<HubEvent>,
) -> Result<HubEvent, HubReceiveError> {
    match receiver.recv().await {
        Ok(HubEvent {
            event: SessionEvent::ResyncRequired { .. },
            ..
        })
        | Err(broadcast::error::RecvError::Lagged(_))
        | Err(broadcast::error::RecvError::Closed) => Err(HubReceiveError::ResyncRequired),
        Ok(event) => Ok(event),
    }
}

#[cfg(test)]
#[path = "provider_session_event_hub_test.rs"]
mod tests;

#[cfg(test)]
#[path = "provider_session_event_hub_node_tap_test.rs"]
mod node_tap_tests;
