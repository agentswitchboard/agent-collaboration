//! The session read service's directory over the Router's durable stores
//! (`mac-cutover/DEL-15`, Lead decision G6).
//!
//! A read address names a session by this machine and the provider's session id. The provider
//! session store says which endpoint holds that id (within the registered read scope, so a
//! launch still waiting on Central is not found); a workspace-bound session's credential says
//! which attachment generation it is on now, and a session bound to no workspace is on the
//! first; the Router's live sessions say whether an agent program runs it. Every lookup reads
//! the stores as they are, with no copy kept on the side, and none loads or starts a session.

use std::sync::Arc;

use collaboration_protocol::SessionRef;
use switchboard_credentials_store::CredentialsStore;
use switchboard_session_read_service::{
    DirectoryLookup, ReadSessionDirectory, SessionDirectoryEntry, SessionLogKey,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use workspace_ids::{AttachmentGeneration, SessionId};

/// Whether an agent program runs a session in this Router run, as the Host's live sessions
/// say.
pub trait LiveSessions: Send + Sync {
    fn is_running(&self, target: &SessionRef) -> bool;
}

/// The read directory over the provider session store, the session credentials and the
/// Router's live sessions.
pub struct StoredSessionReadDirectory {
    sessions: Arc<Mutex<ProviderOperationStore>>,
    credentials: Arc<Mutex<CredentialsStore>>,
    live: Arc<dyn LiveSessions>,
}

impl StoredSessionReadDirectory {
    #[must_use]
    pub fn new(
        sessions: Arc<Mutex<ProviderOperationStore>>,
        credentials: Arc<Mutex<CredentialsStore>>,
        live: Arc<dyn LiveSessions>,
    ) -> Self {
        Self {
            sessions,
            credentials,
            live,
        }
    }

    /// The saved record a load of the session at `session_id` starts it from: the endpoint that
    /// holds it, its working directory and its requested policy (Lead decisions G8, G10). The
    /// same scoped lookup as [`ReadSessionDirectory::locate`]; a store that cannot be read
    /// finds nothing.
    pub async fn saved_session(
        &self,
        session_id: &SessionId,
    ) -> Option<switchboard_session_store::ProviderSessionRecord> {
        let mut sessions = self.sessions.lock().await;
        let target = sessions.session_target(session_id).await.ok()??;
        sessions.session_record(&target).await.ok()?
    }

    /// The session's current attachment generation: its credential's when it is bound to a
    /// workspace, the first otherwise. A store that cannot be read, or a generation it holds
    /// that no address could carry, finds nothing.
    async fn attachment_generation(&self, session_id: &SessionId) -> Option<AttachmentGeneration> {
        let credential = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(session_id)
            .await
            .ok()?;
        match credential {
            None => Some(AttachmentGeneration::INITIAL),
            Some(credential) => u64::try_from(credential.attachment_generation)
                .ok()
                .and_then(|generation| AttachmentGeneration::try_from(generation).ok()),
        }
    }
}

impl ReadSessionDirectory for StoredSessionReadDirectory {
    fn locate<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> DirectoryLookup<'call, SessionDirectoryEntry> {
        Box::pin(async move {
            let target = self
                .sessions
                .lock()
                .await
                .session_target(session_id)
                .await
                .ok()??;
            let attachment_generation = self.attachment_generation(session_id).await?;
            let service_id = String::from(target.endpoint.service_id.clone());
            let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
            Some(SessionDirectoryEntry::for_hub_session(
                &service_id,
                &endpoint_id,
                session_id.as_str(),
                attachment_generation,
                self.live.is_running(&target),
            ))
        })
    }

    fn address_of<'call>(
        &'call self,
        log_key: &'call SessionLogKey,
    ) -> DirectoryLookup<'call, (SessionId, AttachmentGeneration)> {
        Box::pin(async move {
            let (_, _, session_id) = log_key.hub_session()?;
            let session_id: SessionId = session_id.parse().ok()?;
            let located = self.locate(&session_id).await?;
            // The log key must be the one the directory names the session's log by now.
            (located.log_key == *log_key).then_some((session_id, located.attachment_generation))
        })
    }
}

#[cfg(test)]
#[path = "session_read_directory_test.rs"]
mod tests;
