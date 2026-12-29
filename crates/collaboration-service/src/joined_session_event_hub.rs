//! Serve saved metadata and authorized live histories together at the read boundary.
use collaboration_contracts::{
    HubFuture, HubSessionSummary, SessionEventAttachment, SessionEventHub, SessionEventHubError,
    SkillViewAttachment,
};
use message_board::{SessionEndpointRef, SessionRef};
use session_event_model::{ItemCorrelation, SessionState};
use std::{future::Future, pin::Pin, sync::Arc};
use switchboard_session_events::{
    PlacedRouterUserMessage, ProviderSessionEventHub, RouterUserMessage,
    SessionRegistrationScopeLookup, TypedItemsAttachment, TypedItemsFollowPort, TypedItemsSnapshot,
};
use switchboard_session_store_contracts::{SessionDesiredState, SessionStoreReadPort};
use workspace_ids::{CentralSessionId, SessionId, WorkspaceId};

pub struct StoreRegistrationScopeLookup {
    store: Arc<dyn SessionStoreReadPort>,
}

impl StoreRegistrationScopeLookup {
    #[must_use]
    pub fn new(store: Arc<dyn SessionStoreReadPort>) -> Self {
        Self { store }
    }
}

impl SessionRegistrationScopeLookup for StoreRegistrationScopeLookup {
    fn lookup_registered_scope<'a>(
        &'a self,
        session_id: &'a SessionId,
    ) -> Pin<Box<dyn Future<Output = Option<(CentralSessionId, WorkspaceId)>> + Send + 'a>> {
        Box::pin(async move {
            let (_, attachment, id) = self
                .store
                .lookup_registered_scope(session_id)
                .await
                .ok()
                .flatten()?;
            Some((id, attachment.workspace_id))
        })
    }
}

pub struct JoinedSessionEventHub {
    hub: Arc<ProviderSessionEventHub>,
    store: Arc<dyn SessionStoreReadPort>,
}

/// The live hub can lag a durable close or reopen, and is empty after restart.
pub(crate) fn project_saved_state(
    desired: SessionDesiredState,
    live: Option<SessionState>,
) -> SessionState {
    match desired {
        SessionDesiredState::Archived => SessionState::Archived,
        SessionDesiredState::Closed { .. } => SessionState::Closed,
        SessionDesiredState::Open => match live {
            Some(SessionState::Closed | SessionState::Archived) | None => SessionState::Unloaded,
            Some(state) => state,
        },
    }
}

impl JoinedSessionEventHub {
    #[must_use]
    pub fn new(hub: Arc<ProviderSessionEventHub>, store: Arc<dyn SessionStoreReadPort>) -> Self {
        Self { hub, store }
    }

    async fn check_managed_visibility(
        &self,
        session: &SessionRef,
    ) -> Result<(), SessionEventHubError> {
        if self
            .store
            .managed_session_read_denied(&to_stored_session(session)?)
            .await
            .map_err(|_| SessionEventHubError::Unavailable)?
        {
            return Err(SessionEventHubError::SessionNotFound);
        }
        Ok(())
    }

    async fn persisted_session_exists(
        &self,
        session: &SessionRef,
    ) -> Result<bool, SessionEventHubError> {
        self.store
            .session_record(&to_stored_session(session)?)
            .await
            .map(|record| record.is_some())
            .map_err(|_| SessionEventHubError::Unavailable)
    }

    pub async fn place_router_user_message(
        &self,
        session: &SessionRef,
        message: RouterUserMessage,
    ) -> Result<PlacedRouterUserMessage, SessionEventHubError> {
        self.check_managed_visibility(session).await?;
        self.hub
            .place_router_user_message_live(session, message)
            .await
    }

    pub async fn typed_items_snapshot(
        &self,
        session: SessionRef,
    ) -> Result<TypedItemsSnapshot, SessionEventHubError> {
        self.check_managed_visibility(&session).await?;
        self.hub.typed_items_snapshot_live(&session).await
    }

    pub async fn subscribe_typed_items(
        &self,
        session: SessionRef,
    ) -> Result<TypedItemsAttachment, SessionEventHubError> {
        self.check_managed_visibility(&session).await?;
        self.hub.subscribe_typed_items_live(&session).await
    }

    pub async fn fork_message_id(
        &self,
        session: SessionRef,
        item: &switchboard_session_payloads::ItemId,
    ) -> Option<String> {
        self.check_managed_visibility(&session).await.ok()?;
        let key = switchboard_session_events::session_log_key(&session);
        if let Ok(Some(correlation)) = self.hub.typed_item_correlation_live(&session, item).await
            && matches!(
                correlation.family,
                session_event_model::ItemFamily::AgentMessage
                    | session_event_model::ItemFamily::AgentThought
                    | session_event_model::ItemFamily::UserMessage
            )
            && let session_event_model::SourceItemKey::AgentNamed(id) = correlation.source_key
            && !id.trim().is_empty()
        {
            return Some(id);
        }
        self.hub
            .session_log()?
            .item_agent_message_id(&key, item)
            .await
            .ok()
            .flatten()
            .filter(|id| !id.trim().is_empty())
    }
    pub async fn typed_item_correlation(
        &self,
        session: SessionRef,
        item: &switchboard_session_payloads::ItemId,
    ) -> Result<Option<ItemCorrelation>, SessionEventHubError> {
        self.check_managed_visibility(&session).await?;
        self.hub.typed_item_correlation_live(&session, item).await
    }
}

impl TypedItemsFollowPort for JoinedSessionEventHub {
    fn follow_typed_items(&self, session: SessionRef) -> HubFuture<'_, TypedItemsAttachment> {
        Box::pin(async move {
            self.check_managed_visibility(&session).await?;
            if self.hub.live_state(&session).await.is_none()
                && !self.persisted_session_exists(&session).await?
            {
                return Err(SessionEventHubError::SessionNotFound);
            }
            self.hub.follow_typed_items_live(session).await
        })
    }
}

impl SessionEventHub for JoinedSessionEventHub {
    fn skill_view(
        &self,
        session: SessionRef,
        cwd: std::path::PathBuf,
    ) -> HubFuture<'_, SkillViewAttachment> {
        Box::pin(async move {
            if !self
                .sessions(session.endpoint.clone())
                .await?
                .iter()
                .any(|row| row.session == session && row.working_directory == cwd)
            {
                return Err(SessionEventHubError::SessionNotFound);
            }
            self.hub.skill_view_live(session).await
        })
    }

    fn attach(&self, session: SessionRef) -> HubFuture<'_, SessionEventAttachment> {
        Box::pin(async move {
            self.check_managed_visibility(&session).await?;
            let attachment = match self.hub.attach_loaded_live(&session).await {
                Ok(attachment) => attachment,
                Err(SessionEventHubError::SessionNotFound) => {
                    if self.persisted_session_exists(&session).await? {
                        self.hub.attach_or_prepare_live(session.clone()).await?
                    } else {
                        // A concurrent publisher may have loaded history during the read.
                        self.hub.attach_loaded_live(&session).await?
                    }
                }
                Err(error @ SessionEventHubError::Unavailable) => return Err(error),
            };
            self.check_managed_visibility(&session).await?;
            Ok(attachment)
        })
    }

    fn state(&self, session: SessionRef) -> HubFuture<'_, SessionState> {
        Box::pin(async move {
            self.check_managed_visibility(&session).await?;
            // Only a saved Open row can authorize a history that first appears
            // during the lookup. A store miss can serve an existing transient.
            let live_before_read = self.hub.live_state(&session).await;
            let record = self
                .store
                .session_record(&to_stored_session(&session)?)
                .await
                .map_err(|_| SessionEventHubError::Unavailable)?;
            match record {
                Some(row) => {
                    let live = if row.desired_state == SessionDesiredState::Open {
                        self.hub.live_state(&session).await
                    } else {
                        None
                    };
                    Ok(project_saved_state(row.desired_state, live))
                }
                None => {
                    let live = live_before_read.ok_or(SessionEventHubError::SessionNotFound)?;
                    self.check_managed_visibility(&session).await?;
                    Ok(live)
                }
            }
        })
    }

    fn sessions(&self, endpoint: SessionEndpointRef) -> HubFuture<'_, Vec<HubSessionSummary>> {
        Box::pin(async move {
            let records = self
                .store
                .list_sessions(&to_stored_endpoint(&endpoint)?)
                .await
                .map_err(|_| SessionEventHubError::Unavailable)?;
            let mut sessions = Vec::with_capacity(records.len());
            let mut metadata = Vec::with_capacity(records.len());
            let mut skipped_ids = Vec::new();
            let mut count = 0usize;
            for entry in records {
                match (
                    from_stored_session(&entry.target),
                    entry.approver.to_board_identity(),
                ) {
                    (Ok(session), Ok(approver)) => {
                        sessions.push(session);
                        metadata.push((entry, approver));
                    }
                    _ => {
                        count += 1;
                        if skipped_ids.len() < 20 {
                            skipped_ids.push(String::from(entry.target.session_id));
                        }
                    }
                }
            }
            if count > 0 {
                tracing::error!(agent_program = ?endpoint.endpoint_id.as_str(), count, ?skipped_ids, "skipping invalid session addresses or approvers");
            }
            let overlays = self.hub.live_session_overlays_for(&sessions).await;
            Ok(metadata
                .into_iter()
                .zip(sessions)
                .map(|((entry, approver), session)| {
                    let live = overlays.get(&session);
                    HubSessionSummary {
                        session,
                        approver,
                        working_directory: String::from(entry.working_directory).into(),
                        updated_at_seconds: live
                            .and_then(|h| h.updated_at_seconds)
                            .unwrap_or_else(|| entry.updated_at_ms.div_euclid(1000)),
                        state: project_saved_state(
                            entry.desired_state,
                            live.map(|h| h.state.clone()),
                        ),
                        preview: live.map_or_else(String::new, |h| h.preview.clone()),
                        name: live.and_then(|h| h.name.clone()),
                        model: live.and_then(|h| h.model.clone()),
                        mode: live.and_then(|h| h.mode.clone()),
                    }
                })
                .collect())
        })
    }
}

fn to_stored_session(
    session: &SessionRef,
) -> Result<collaboration_protocol::SessionRef, SessionEventHubError> {
    Ok(collaboration_protocol::SessionRef {
        endpoint: to_stored_endpoint(&session.endpoint)?,
        session_id: collaboration_protocol::SessionId::try_from(
            session.session_id.as_str().to_owned(),
        )
        .map_err(|_| SessionEventHubError::Unavailable)?,
    })
}

fn to_stored_endpoint(
    endpoint: &SessionEndpointRef,
) -> Result<collaboration_protocol::EndpointRef, SessionEventHubError> {
    Ok(collaboration_protocol::EndpointRef {
        service_id: collaboration_protocol::UuidIdentity::try_from(
            endpoint.service_id.as_str().to_owned(),
        )
        .map_err(|_| SessionEventHubError::Unavailable)?,
        endpoint_id: collaboration_protocol::EndpointId::try_from(
            endpoint.endpoint_id.as_str().to_owned(),
        )
        .map_err(|_| SessionEventHubError::Unavailable)?,
    })
}

fn from_stored_session(
    session: &collaboration_protocol::SessionRef,
) -> Result<SessionRef, SessionEventHubError> {
    Ok(SessionRef {
        endpoint: SessionEndpointRef {
            service_id: message_board::ServiceId::try_from(String::from(
                session.endpoint.service_id.clone(),
            ))
            .map_err(|_| SessionEventHubError::Unavailable)?,
            endpoint_id: message_board::EndpointId::try_from(String::from(
                session.endpoint.endpoint_id.clone(),
            ))
            .map_err(|_| SessionEventHubError::Unavailable)?,
        },
        session_id: message_board::SessionId::try_from(String::from(session.session_id.clone()))
            .map_err(|_| SessionEventHubError::Unavailable)?,
    })
}

#[cfg(test)]
#[path = "joined_session_follow_test.rs"]
mod follow_tests;
#[cfg(test)]
#[path = "joined_session_event_hub_test.rs"]
mod tests;

#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn provider_hub_fixture(
    store: Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    capacity: usize,
) -> (Arc<ProviderSessionEventHub>, Arc<JoinedSessionEventHub>) {
    let shared = Arc::new(switchboard_session_store::SharedSessionStore::new(store));
    let live = Arc::new(ProviderSessionEventHub::with_capacity(
        clock,
        Arc::new(StoreRegistrationScopeLookup::new(shared.clone())),
        capacity,
    ));
    let joined = Arc::new(JoinedSessionEventHub::new(live.clone(), shared));
    (live, joined)
}

#[cfg(test)]
#[path = "joined_session_oracle_test.rs"]
mod oracle;
