//! Snapshots and subscriptions over the live history of one provider session.
use super::{ProviderSessionEventHub, SessionHistory, TypedItemsAttachment, TypedItemsSnapshot};
use collaboration_contracts::{SessionEventAttachment, SessionEventHubError, SkillViewAttachment};
use message_board::SessionRef;
use session_event_model::{ItemCorrelation, SessionState};
use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};
use tokio::sync::Mutex;
use workspace_ids::{CentralSessionId, SessionId, WorkspaceId};

type ScopeFuture<'a> =
    Pin<Box<dyn Future<Output = Option<(CentralSessionId, WorkspaceId)>> + Send + 'a>>;
/// Supplies the Central registration needed to bind a durable log header.
pub trait SessionRegistrationScopeLookup: Send + Sync {
    fn lookup_registered_scope<'a>(&'a self, session_id: &'a SessionId) -> ScopeFuture<'a>;
}

/// Starts the command owner's output watch, including for a saved, unloaded session.
pub trait TypedItemsFollowPort: Send + Sync {
    fn follow_typed_items(
        &self,
        session: SessionRef,
    ) -> collaboration_contracts::HubFuture<'_, TypedItemsAttachment>;
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct LiveSessionOverlay {
    pub state: SessionState,
    pub waiting_approval: bool,
    pub updated_at_seconds: Option<i64>,
    pub preview: String,
    pub name: Option<String>,
    pub model: Option<String>,
    pub mode: Option<String>,
}

impl SessionHistory {
    pub(super) fn clear_inactive_waits(&mut self, state: &SessionState) {
        if matches!(
            state,
            SessionState::Closed | SessionState::Archived | SessionState::Unloaded
        ) {
            self.open_approval_waits.clear();
        }
    }
    fn waiting_approval(&self) -> bool {
        matches!(self.state, SessionState::Running | SessionState::Idle)
            && !self.open_approval_waits.is_empty()
    }
    fn overlay(&self) -> LiveSessionOverlay {
        LiveSessionOverlay {
            state: self.state.clone(),
            waiting_approval: self.waiting_approval(),
            updated_at_seconds: self.inventory_metadata.latest_activity_at_seconds(),
            preview: self.inventory_metadata.preview().to_owned(),
            name: self.inventory_metadata.name().map(str::to_owned),
            model: self.settings.as_ref().and_then(|s| s.model.clone()),
            mode: self.settings.as_ref().and_then(|s| s.mode.clone()),
        }
    }

    fn attach_events(&self) -> SessionEventAttachment {
        SessionEventAttachment {
            snapshot: self.snapshot(),
            receiver: self.sender.subscribe(),
            epoch: self.replay_epoch,
            latest_issued_sequence: self.next_sequence - 1,
        }
    }
}

// These operations project memory only. External readers must first pass the
// visibility checks in the service that combines saved rows and live history.
impl ProviderSessionEventHub {
    pub async fn mark_approval_wait_opened(&self, session: &SessionRef, private_ref: String) {
        if let Ok(history) = self.loaded_history(session).await {
            let mut history = history.lock().await;
            if !history.saved_inactive() {
                history.open_approval_waits.insert(private_ref);
            }
        }
    }
    pub async fn mark_approval_wait_closed(&self, session: &SessionRef, private_ref: &str) {
        if let Ok(history) = self.loaded_history(session).await {
            history.lock().await.open_approval_waits.remove(private_ref);
        }
    }
    pub async fn is_waiting_approval(&self, session: &SessionRef) -> bool {
        match self.loaded_history(session).await {
            Ok(history) => history.lock().await.waiting_approval(),
            Err(_) => false,
        }
    }
    #[cfg(feature = "test-support")]
    pub async fn typed_subscriber_count_for_test(&self, session: &SessionRef) -> usize {
        let Ok(history) = self.loaded_history(session).await else {
            return 0;
        };
        history.lock().await.typed.subscriber_count()
    }

    pub(super) async fn loaded_history(
        &self,
        session: &SessionRef,
    ) -> Result<Arc<Mutex<SessionHistory>>, SessionEventHubError> {
        self.histories
            .lock()
            .await
            .get(session)
            .cloned()
            .ok_or(SessionEventHubError::SessionNotFound)
    }

    pub(super) async fn prepare_history(&self, session: SessionRef) -> Arc<Mutex<SessionHistory>> {
        self.histories
            .lock()
            .await
            .entry(session)
            .or_insert_with(|| Arc::new(Mutex::new(SessionHistory::new(self.subscriber_capacity))))
            .clone()
    }

    pub async fn live_state(&self, session: &SessionRef) -> Option<SessionState> {
        Some(
            self.loaded_history(session)
                .await
                .ok()?
                .lock()
                .await
                .state
                .clone(),
        )
    }

    pub async fn live_session_overlay(&self, session: &SessionRef) -> Option<LiveSessionOverlay> {
        Some(
            self.loaded_history(session)
                .await
                .ok()?
                .lock()
                .await
                .overlay(),
        )
    }

    pub async fn live_session_overlays_for(
        &self,
        sessions: &[SessionRef],
    ) -> BTreeMap<SessionRef, LiveSessionOverlay> {
        // Snapshot membership together, then release the map before waiting on any history.
        let selected = {
            let histories = self.histories.lock().await;
            sessions
                .iter()
                .filter_map(|session| histories.get(session).map(|h| (session.clone(), h.clone())))
                .collect::<Vec<_>>()
        };
        let mut overlays = BTreeMap::new();
        for (session, history) in selected {
            overlays.insert(session, history.lock().await.overlay());
        }
        overlays
    }

    pub async fn attach_loaded_live(
        &self,
        session: &SessionRef,
    ) -> Result<SessionEventAttachment, SessionEventHubError> {
        Ok(self
            .loaded_history(session)
            .await?
            .lock()
            .await
            .attach_events())
    }

    pub async fn attach_or_prepare_live(
        &self,
        session: SessionRef,
    ) -> Result<SessionEventAttachment, SessionEventHubError> {
        Ok(self
            .prepare_history(session)
            .await
            .lock()
            .await
            .attach_events())
    }

    pub async fn skill_view_live(
        &self,
        session: SessionRef,
    ) -> Result<SkillViewAttachment, SessionEventHubError> {
        let receiver = self
            .prepare_history(session)
            .await
            .lock()
            .await
            .skill_view
            .subscribe();
        let snapshot = receiver.borrow().clone();
        Ok(SkillViewAttachment { snapshot, receiver })
    }

    pub async fn typed_items_snapshot_live(
        &self,
        session: &SessionRef,
    ) -> Result<TypedItemsSnapshot, SessionEventHubError> {
        let history = self.loaded_history(session).await?;
        let history = history.lock().await;
        Ok(history.typed.snapshot(history.replay_epoch))
    }

    pub async fn subscribe_typed_items_live(
        &self,
        session: &SessionRef,
    ) -> Result<TypedItemsAttachment, SessionEventHubError> {
        let history = self.loaded_history(session).await?;
        let history = history.lock().await;
        Ok(history.typed.attach(history.replay_epoch))
    }

    pub async fn follow_typed_items_live(
        &self,
        session: SessionRef,
    ) -> Result<TypedItemsAttachment, SessionEventHubError> {
        let history = self.prepare_history(session).await;
        let history = history.lock().await;
        Ok(history.typed.attach(history.replay_epoch))
    }

    pub async fn typed_item_correlation_live(
        &self,
        session: &SessionRef,
        item: &switchboard_session_payloads::ItemId,
    ) -> Result<Option<ItemCorrelation>, SessionEventHubError> {
        Ok(self
            .loaded_history(session)
            .await?
            .lock()
            .await
            .typed
            .correlation_of(item))
    }

    pub async fn retire_attachment_history(
        &self,
        session: &SessionRef,
    ) -> Result<(), SessionEventHubError> {
        if let Ok(history) = self.loaded_history(session).await {
            history
                .lock()
                .await
                .reset_owner_history(false)
                .map_err(|_| SessionEventHubError::Unavailable)?;
        }
        Ok(())
    }
}
