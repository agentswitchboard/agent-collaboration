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
use switchboard_session_read_service::{BindingChanges, BindingLease};
use switchboard_session_read_service::{
    DirectoryLookup, ReadSessionDirectory, SessionDirectoryEntry, SessionLogKey,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use workspace_ids::{AttachmentGeneration, MachineId, SessionId, WorkspaceId};

/// Whether an agent program runs a session in this Router run, as the Host's live sessions
/// say.
pub trait LiveSessions: Send + Sync {
    fn is_running(&self, target: &SessionRef) -> bool;
}

/// The read directory over the provider session store, the session credentials and the
/// Router's live sessions.
///
/// Whenever both stores are held together, acquire `sessions` (`ProviderOperationStore`)
/// before `credentials` (`CredentialsStore`). This order applies across the Router,
/// including `locate`, `registered_workspaces` and the lease returned by `hold_entry`.
/// Writers that take one lock at a time, such as `provider_registration_calls`, must
/// drop the credentials guard before acquiring the provider store.
pub struct StoredSessionReadDirectory {
    sessions: Arc<Mutex<ProviderOperationStore>>,
    credentials: Arc<Mutex<CredentialsStore>>,
    live: Arc<dyn LiveSessions>,
}

pub struct RegisteredWorkspace {
    pub service_id: String,
    pub endpoint_id: String,
    pub session_id: String,
    pub workspace_id: WorkspaceId,
    pub attachment_generation: u64,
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

    pub async fn subscribe_commits(&self) -> BindingChanges {
        let (sessions, read_scope) = {
            let store = self.sessions.lock().await;
            (
                store.subscribe_commits(),
                store.subscribe_read_scope_changes(),
            )
        };
        let credentials = self.credentials.lock().await.subscribe_commits();
        BindingChanges {
            sessions,
            credentials,
            read_scope,
        }
    }

    /// Read both sides under the same lock order as a guarded release.
    pub async fn registered_workspaces(
        &self,
        machine: &MachineId,
        organization: &str,
    ) -> Option<Vec<RegisteredWorkspace>> {
        let mut sessions = self.sessions.lock().await;
        let mut credentials = self.credentials.lock().await;
        let rows = sessions.list_registered_scopes().await.ok()?;
        let mut by_session = std::collections::BTreeMap::new();
        for credential in credentials.list_session_credentials().await.ok()? {
            let key = credential.agent_session_id.clone();
            if by_session.insert(key, credential).is_some() {
                return None;
            }
        }
        let mut result = Vec::new();
        for row in rows {
            let target = row.target;
            let attachment = row.attachment;
            let session_id = String::from(target.session_id.clone());
            let key: SessionId = session_id.parse().ok()?;
            let Some(credential) = by_session.get(&key) else {
                continue;
            };
            if &attachment.machine_id != machine
                || attachment.organization_id.as_str() != organization
                || !super::credential_matches_binding(
                    credential,
                    &target,
                    &attachment,
                    &row.binding,
                )
            {
                continue;
            }
            result.push(RegisteredWorkspace {
                service_id: String::from(target.endpoint.service_id),
                endpoint_id: String::from(target.endpoint.endpoint_id),
                session_id,
                workspace_id: attachment.workspace_id,
                attachment_generation: u64::try_from(credential.attachment_generation).ok()?,
            });
        }
        Some(result)
    }

    async fn lookup(
        &self,
        sessions: &mut ProviderOperationStore,
        credentials: &mut CredentialsStore,
        id: &SessionId,
    ) -> Option<SessionDirectoryEntry> {
        let target = sessions.session_target(id).await.ok()??;
        let registration = sessions.lookup_registered_scope(id).await.ok()?;
        let credential = credentials
            .lookup_session_credential_by_agent_session_id(id)
            .await
            .ok()?;
        let (workspace_id, generation) = match (registration, credential) {
            (None, None) => (None, AttachmentGeneration::INITIAL),
            (Some((registered, attachment, central)), Some(row))
                if registered == target
                    && central == row.central_session_id
                    && super::attachment_matches_credential(&row, &target, &attachment) =>
            {
                (
                    Some(attachment.workspace_id),
                    AttachmentGeneration::try_from(u64::try_from(row.attachment_generation).ok()?)
                        .ok()?,
                )
            }
            _ => return None,
        };
        let mut entry = SessionDirectoryEntry::for_hub_session(
            &String::from(target.endpoint.service_id.clone()),
            &String::from(target.endpoint.endpoint_id.clone()),
            id.as_str(),
            generation,
            self.live.is_running(&target),
        );
        entry.workspace_id = workspace_id;
        Some(entry)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl crate::ProviderSessionRegistration {
    /// Directory for a fixture with saved sessions and no running agents.
    #[must_use]
    pub fn saved_read_directory_for_test(&self) -> StoredSessionReadDirectory {
        struct SavedOnly;
        impl LiveSessions for SavedOnly {
            fn is_running(&self, _: &SessionRef) -> bool {
                false
            }
        }
        StoredSessionReadDirectory::new(
            self.store.clone(),
            self.credentials.clone(),
            Arc::new(SavedOnly),
        )
    }
}

impl ReadSessionDirectory for StoredSessionReadDirectory {
    fn locate<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> DirectoryLookup<'call, SessionDirectoryEntry> {
        Box::pin(async move {
            let mut sessions = self.sessions.lock().await;
            let mut credentials = self.credentials.lock().await;
            self.lookup(&mut sessions, &mut credentials, session_id)
                .await
        })
    }

    fn binding_changes(&self) -> DirectoryLookup<'_, BindingChanges> {
        Box::pin(async move { Some(self.subscribe_commits().await) })
    }

    fn hold_entry<'a>(
        &'a self,
        id: &'a SessionId,
        expected: &'a SessionDirectoryEntry,
    ) -> DirectoryLookup<'a, BindingLease<'a>> {
        Box::pin(async move {
            let mut sessions = self.sessions.lock().await;
            let mut credentials = self.credentials.lock().await;
            let actual = self.lookup(&mut sessions, &mut credentials, id).await?;
            actual
                .same_binding(expected)
                .then(|| Box::new((sessions, credentials)) as BindingLease<'a>)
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
