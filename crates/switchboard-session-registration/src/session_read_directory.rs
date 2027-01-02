//! The session read service's directory over the Router's durable stores
//! (`mac-cutover/DEL-15`, Lead decision G6).
//!
//! Any provider record reserves its session id, even while registration is pending or after
//! it ends. Only an id absent from that store can use its interactive credential to identify
//! the endpoint and workspace. Both paths consult the current read scope and live sessions.
//! Looking up a session never loads or starts it.

use std::sync::Arc;

use collaboration_protocol::{EndpointRef, SessionRef};
use switchboard_credentials_store::{CredentialsStore, StoredSessionCredential};
use switchboard_session_read_service::{BindingChange, BindingChanges, BindingLease};
use switchboard_session_read_service::{
    DirectoryLookup, ReadSessionDirectory, SessionDirectoryEntry, SessionLogKey,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderRegistrationAttachment;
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

fn interactive_binding(
    sessions: &ProviderOperationStore,
    credential: &StoredSessionCredential,
) -> Option<(
    SessionRef,
    ProviderRegistrationAttachment,
    AttachmentGeneration,
)> {
    let target = SessionRef {
        endpoint: EndpointRef {
            service_id: credential.endpoint_service_id.clone().try_into().ok()?,
            endpoint_id: credential.endpoint_id.clone().try_into().ok()?,
        },
        session_id: credential
            .agent_session_id
            .as_str()
            .to_owned()
            .try_into()
            .ok()?,
    };
    let generation =
        AttachmentGeneration::try_from(u64::try_from(credential.attachment_generation).ok()?)
            .ok()?;
    let attachment = ProviderRegistrationAttachment {
        machine_id: credential.machine_id.clone(),
        organization_id: credential.organization_id.parse().ok()?,
        enrollment_id: credential.enrollment_id.parse().ok()?,
        workspace_id: credential.workspace_id.clone(),
    };
    sessions
        .allows_attachment_read(&target, &attachment)
        .then_some((target, attachment, generation))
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
    ) -> Option<switchboard_session_store_contracts::ProviderSessionRecord> {
        let mut sessions = self.sessions.lock().await;
        let target = sessions.session_target(session_id).await.ok()??;
        sessions.session_record(&target).await.ok()?
    }

    pub async fn subscribe_commits(&self) -> BindingChanges {
        let store = self.sessions.lock().await;
        let credentials = self.credentials.lock().await;
        BindingChanges::new(
            store.subscribe_commits(),
            credentials.subscribe_commits(),
            store.subscribe_read_scope_changes(),
            store.session_row_writes(),
        )
        .with_binding_writes(
            store.subscribe_binding_writes(),
            credentials.subscribe_binding_writes(),
        )
    }

    pub async fn take_binding_change(&self, changes: &mut BindingChanges) -> BindingChange {
        let _sessions = self.sessions.lock().await;
        let _credentials = self.credentials.lock().await;
        changes.take_change()
    }

    /// Outer None fences the feed. An inner None withdraws only this address.
    pub async fn registered_workspace_for_session(
        &self,
        machine: &MachineId,
        organization: &str,
        id: &SessionId,
    ) -> Option<Option<RegisteredWorkspace>> {
        let mut sessions = self.sessions.lock().await;
        let mut credentials = self.credentials.lock().await;
        let binding = if !sessions.has_any_provider_session_record(id).await.ok()? {
            credentials
                .lookup_session_credential_by_agent_session_id(id)
                .await
                .ok()?
                .and_then(|credential| interactive_binding(&sessions, &credential))
        } else if let Some((target, attachment, central)) =
            sessions.lookup_registered_scope(id).await.ok()?
        {
            let Some(credential) = credentials
                .lookup_session_credential_by_agent_session_id(id)
                .await
                .ok()?
            else {
                return Some(None);
            };
            if !sessions.allows_attachment_read(&target, &attachment)
                || !super::credential_matches_binding(
                    &credential,
                    &target,
                    &attachment,
                    &switchboard_session_store_contracts::ProviderSessionBinding::new(central),
                )
            {
                return Some(None);
            }
            Some((
                target,
                attachment,
                AttachmentGeneration::try_from(credential.attachment_generation).ok()?,
            ))
        } else {
            sessions
                .archived_session(id)
                .await
                .ok()?
                .map(|row| (row.target, row.attachment, row.generation))
        };
        if let Some((target, _, _)) = &binding
            && sessions
                .side_session(target)
                .await
                .ok()?
                .is_some_and(|side| {
                    !matches!(
                        side.lifetime,
                        switchboard_session_store::side_session_records::LeaseLifetime::Kept
                    )
                })
        {
            return Some(None);
        }
        Some(binding.and_then(|(target, attachment, generation)| {
            scoped_workspace(machine, organization, target, attachment, generation)
        }))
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
        let managed_ids = sessions.managed_session_ids().await.ok()?;
        let mut by_session = std::collections::BTreeMap::new();
        for credential in credentials.complete_session_credentials().await.ok()? {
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
        for (session_id, credential) in &by_session {
            if managed_ids.contains(session_id.as_str()) {
                continue;
            }
            let Some((target, attachment, generation)) = interactive_binding(&sessions, credential)
            else {
                continue;
            };
            result.extend(scoped_workspace(
                machine,
                organization,
                target,
                attachment,
                generation,
            ));
        }
        for row in sessions.list_archived_sessions().await.ok()? {
            result.extend(scoped_workspace(
                machine,
                organization,
                row.target,
                row.attachment,
                row.generation,
            ));
        }
        let mut hidden = vec![false; result.len()];
        for (page, bindings) in hidden.chunks_mut(128).zip(result.chunks(128)) {
            let keys: Vec<_> = bindings
                .iter()
                .map(|binding| {
                    (
                        binding.service_id.as_str(),
                        binding.endpoint_id.as_str(),
                        binding.session_id.as_str(),
                    )
                })
                .collect();
            for index in sessions.hidden_side_bindings(&keys).await.ok()? {
                *page.get_mut(index)? = true;
            }
        }
        Some(
            result
                .into_iter()
                .zip(hidden)
                .filter_map(|(row, private)| (!private).then_some(row))
                .collect(),
        )
    }

    async fn lookup(
        &self,
        sessions: &mut ProviderOperationStore,
        credentials: &mut CredentialsStore,
        id: &SessionId,
    ) -> Option<SessionDirectoryEntry> {
        if !sessions.has_any_provider_session_record(id).await.ok()? {
            let credential = credentials
                .lookup_session_credential_by_agent_session_id(id)
                .await
                .ok()??;
            let (target, attachment, generation) = interactive_binding(sessions, &credential)?;
            let mut entry = SessionDirectoryEntry::for_hub_session(
                &credential.endpoint_service_id,
                &credential.endpoint_id,
                id.as_str(),
                generation,
                self.live.is_running(&target),
            );
            entry.workspace_id = Some(attachment.workspace_id);
            return Some(entry);
        }
        let target = sessions.session_target(id).await.ok()??;
        let registration = sessions.lookup_registered_scope(id).await.ok()?;
        let credential = credentials
            .lookup_session_credential_by_agent_session_id(id)
            .await
            .ok()?;
        let (workspace_id, generation) = match (registration, credential) {
            // An ended-for-good record has no credential either. Only legacy rows
            // are local; history resolves archived attachments at their saved generation.
            (None, None)
                if matches!(
                    sessions.provider_registration_state(&target).await.ok()?,
                    Some(switchboard_session_store_contracts::ProviderRegistrationState::Legacy)
                ) =>
            {
                (None, AttachmentGeneration::INITIAL)
            }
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

async fn archived_history(
    sessions: &mut ProviderOperationStore,
    id: &SessionId,
) -> Option<SessionDirectoryEntry> {
    let row = sessions.archived_session(id).await.ok()??;
    let mut entry = SessionDirectoryEntry::for_hub_session(
        &String::from(row.target.endpoint.service_id),
        &String::from(row.target.endpoint.endpoint_id),
        id.as_str(),
        row.generation,
        false,
    );
    entry.workspace_id = Some(row.attachment.workspace_id);
    Some(entry)
}
fn target_for_log(log: &SessionLogKey) -> Option<SessionRef> {
    let (service, endpoint, agent) = log.hub_session()?;
    Some(SessionRef {
        endpoint: EndpointRef {
            service_id: service.to_owned().try_into().ok()?,
            endpoint_id: endpoint.to_owned().try_into().ok()?,
        },
        session_id: agent.to_owned().try_into().ok()?,
    })
}

impl ReadSessionDirectory for StoredSessionReadDirectory {
    fn side_access<'a>(
        &'a self,
        entry: &'a SessionDirectoryEntry,
        person: &'a workspace_ids::PersonId,
        lease: Option<&'a workspace_ids::SideLeaseId>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        follow: bool,
    ) -> DirectoryLookup<'a, (bool, Box<dyn Send + Sync>)> {
        Box::pin(async move {
            use switchboard_session_store::side_session_records::LeaseLifetime;
            let normal = (false, Box::new(()) as Box<dyn Send + Sync>);
            let target = target_for_log(&entry.log_key)?;
            let mut store = self.sessions.lock().await;
            store.flush_side_disconnects().await.ok()?;
            let Some(side) = store.side_session(&target).await.ok()? else {
                return Some(normal);
            };
            if matches!(side.lifetime, LeaseLifetime::Kept) {
                return Some(normal);
            }
            if side.workspace != entry.workspace_id
                || !side.permits_access(person, lease, clock.utc_now().timestamp_millis())
            {
                return None;
            }
            let guard = if follow {
                store
                    .follow_side(&side, Box::new(move || clock.utc_now().timestamp_millis()))
                    .await
                    .ok()?
            } else {
                Box::new(())
            };
            Some((true, guard))
        })
    }

    fn archived<'a>(&'a self, id: &'a SessionId) -> DirectoryLookup<'a, SessionDirectoryEntry> {
        Box::pin(async move { archived_history(&mut *self.sessions.lock().await, id).await })
    }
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
            let actual = match self.lookup(&mut sessions, &mut credentials, id).await {
                Some(entry) => entry,
                None => archived_history(&mut sessions, id).await?,
            };
            // An already admitted stream must also stop releasing frames on disposal.
            if sessions
                .side_session(&target_for_log(&actual.log_key)?)
                .await
                .ok()?
                .is_some_and(|side| {
                    matches!(
                        side.lifetime,
                        switchboard_session_store::side_session_records::LeaseLifetime::Disposed
                    )
                })
            {
                return None;
            }
            actual
                .same_binding(expected)
                .then(|| Box::new((sessions, credentials)) as BindingLease<'a>)
        })
    }

    fn search_address<'call>(
        &'call self,
        log_key: &'call SessionLogKey,
        person: &'call workspace_ids::PersonId,
        lease: Option<&'call workspace_ids::SideLeaseId>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> DirectoryLookup<'call, (SessionId, AttachmentGeneration)> {
        Box::pin(async move {
            let (_, _, agent) = log_key.hub_session()?;
            let id = agent.parse().ok()?;
            let entry = self.history(&id).await?;
            self.side_access(&entry, person, lease, clock, false)
                .await?;
            (&entry.log_key == log_key).then_some((id, entry.attachment_generation))
        })
    }

    fn address_of<'call>(
        &'call self,
        log_key: &'call SessionLogKey,
    ) -> DirectoryLookup<'call, (SessionId, AttachmentGeneration)> {
        Box::pin(async move {
            let (_, _, session_id) = log_key.hub_session()?;
            let session_id: SessionId = session_id.parse().ok()?;
            let target = target_for_log(log_key)?;
            if self
                .sessions
                .lock()
                .await
                .side_session(&target)
                .await
                .ok()?
                .is_some_and(|s| {
                    !matches!(
                        s.lifetime,
                        switchboard_session_store::side_session_records::LeaseLifetime::Kept
                    )
                })
            {
                return None;
            }
            let located = self.history(&session_id).await?;
            // The log key must be the one the directory names the session's log by now.
            (located.log_key == *log_key).then_some((session_id, located.attachment_generation))
        })
    }
}

fn scoped_workspace(
    machine: &MachineId,
    organization: &str,
    target: SessionRef,
    attachment: ProviderRegistrationAttachment,
    generation: AttachmentGeneration,
) -> Option<RegisteredWorkspace> {
    (&attachment.machine_id == machine && attachment.organization_id.as_str() == organization).then(
        || RegisteredWorkspace {
            service_id: String::from(target.endpoint.service_id),
            endpoint_id: String::from(target.endpoint.endpoint_id),
            session_id: String::from(target.session_id),
            workspace_id: attachment.workspace_id,
            attachment_generation: generation.get(),
        },
    )
}

#[cfg(test)]
#[path = "session_read_directory_test.rs"]
mod tests;
