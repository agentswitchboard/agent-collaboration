//! Existing local session sources viewed through the custody inventory port.

use crate::ExternalProviderSupervisor;
pub use crate::recipient_antigravity_inventory::AntigravityCliSessionInventory;
pub use crate::recipient_codex_inventory::CodexSessionInventory;
pub use crate::recipient_terminal_inventory::ClaudeTerminalSessionInventory;
use collaboration_protocol::ProviderKind;
use collaboration_protocol::{EndpointId, EndpointRef, SessionRef, UuidIdentity};
use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
use std::{future::Future, pin::Pin, sync::Arc};
use switchboard_message_custody::recipient_sessions::{
    SessionId, SessionInventory, SessionInventoryAnswer, SessionInventoryPart,
    SessionInventorySource,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

const UNAVAILABLE: SessionInventoryAnswer = SessionInventoryAnswer::AtLeast(0);

const fn complete(at_least: usize) -> SessionInventoryAnswer {
    SessionInventoryAnswer::Complete(at_least)
}

/// The managed sessions of every built-in agent endpoint on this Host.
pub struct ManagedProviderSessionInventory {
    /// Each built-in endpoint, with the source its evidence is reported as.
    endpoints: Vec<(EndpointRef, SessionInventorySource)>,
    store: Option<Arc<Mutex<ProviderOperationStore>>>,
    supervisor: Option<Arc<ExternalProviderSupervisor>>,
}

impl ManagedProviderSessionInventory {
    pub fn new(
        service_id: UuidIdentity,
        store: Option<Arc<Mutex<ProviderOperationStore>>>,
        supervisor: Option<Arc<ExternalProviderSupervisor>>,
    ) -> Result<Self, collaboration_protocol::IdentityError> {
        let endpoints = ProviderKind::ALL
            .into_iter()
            .map(|provider| {
                let endpoint = EndpointRef {
                    service_id: service_id.clone(),
                    endpoint_id: EndpointId::try_from(provider.canonical_endpoint_id().to_owned())?,
                };
                let source = match provider {
                    ProviderKind::ClaudeCode => SessionInventorySource::ManagedClaude,
                    ProviderKind::Antigravity => SessionInventorySource::ManagedAntigravity,
                    ProviderKind::Cursor => SessionInventorySource::Independent,
                };
                Ok((endpoint, source))
            })
            .collect::<Result<Vec<_>, collaboration_protocol::IdentityError>>()?;
        Ok(Self {
            endpoints,
            store,
            supervisor,
        })
    }

    fn lookup_endpoint(
        &self,
        target: SessionRef,
        source: SessionInventorySource,
    ) -> SessionInventoryPart<'_> {
        let owner_knows = self
            .supervisor
            .as_ref()
            .and_then(|supervisor| supervisor.owner_session_snapshot(&target))
            .is_some_and(|snapshot| {
                matches!(
                    snapshot.lifecycle,
                    SessionLifecycle::Live { .. } | SessionLifecycle::Loading { .. }
                )
            });
        let observed = SessionInventoryAnswer::AtLeast(usize::from(owner_knows));
        SessionInventoryPart {
            source,
            observed,
            read: Box::pin(async move {
                let Some(store) = &self.store else {
                    return observed;
                };
                match store.lock().await.session_record(&target).await {
                    Ok(record) => complete(usize::from(owner_knows || record.is_some())),
                    Err(_) => observed,
                }
            }),
        }
    }

    fn endpoint_parts(&self, session_id: &SessionId) -> Option<Vec<SessionInventoryPart<'_>>> {
        let session_id =
            collaboration_protocol::SessionId::try_from(session_id.as_str().to_owned()).ok()?;
        Some(
            self.endpoints
                .iter()
                .map(|(endpoint, source)| {
                    let target = SessionRef {
                        endpoint: endpoint.clone(),
                        session_id: session_id.clone(),
                    };
                    self.lookup_endpoint(target, *source)
                })
                .collect(),
        )
    }
}

impl SessionInventory for ManagedProviderSessionInventory {
    fn lookup_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = SessionInventoryAnswer> + Send + 'lookup>> {
        Box::pin(async move {
            let Some(parts) = self.endpoint_parts(session_id) else {
                return UNAVAILABLE;
            };
            futures_util::future::join_all(parts.into_iter().map(|part| part.read))
                .await
                .into_iter()
                .reduce(SessionInventoryAnswer::merge)
                .unwrap_or(UNAVAILABLE)
        })
    }

    fn lookup_parts<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
        _deadline: Option<router_clock::ClockInstant>,
    ) -> Vec<SessionInventoryPart<'lookup>> {
        match self.endpoint_parts(session_id) {
            Some(parts) => parts,
            None => vec![SessionInventoryPart {
                source: SessionInventorySource::ManagedClaude,
                observed: UNAVAILABLE,
                read: Box::pin(std::future::ready(UNAVAILABLE)),
            }],
        }
    }
}

#[cfg(test)]
#[path = "recipient_session_inventory_test.rs"]
pub(crate) mod tests;

/// Chats admitted with `codex-router session admit` under this Mac's active enrollment,
/// known from `credentials.sqlite`.
pub struct AdmittedInteractiveSessionInventory {
    credentials: std::sync::Weak<
        std::sync::OnceLock<switchboard_session_registration::InteractiveSessionCredentials>,
    >,
}

impl AdmittedInteractiveSessionInventory {
    pub fn new(
        credentials: std::sync::Weak<
            std::sync::OnceLock<switchboard_session_registration::InteractiveSessionCredentials>,
        >,
    ) -> Self {
        Self { credentials }
    }
}

use switchboard_message_custody::handover_notice::{
    AdmittedEndpoint, HarnessKind, NoticeFuture, SessionRef as MailSessionRef,
};

impl AdmittedEndpoint for AdmittedInteractiveSessionInventory {
    fn endpoint<'a>(
        &'a self,
        target: &'a MailSessionRef,
    ) -> NoticeFuture<'a, Result<Option<HarnessKind>, ()>> {
        Box::pin(async move {
            let slot = self.credentials.upgrade().ok_or(())?;
            let credentials = slot.get().ok_or(())?;
            credentials
                .active_interactive_endpoint(target)
                .await
                .map_err(|_| ())
        })
    }
}

impl SessionInventory for AdmittedInteractiveSessionInventory {
    fn lookup_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = SessionInventoryAnswer> + Send + 'lookup>> {
        Box::pin(async move {
            // Before startup installs the store, or once the Host retires it, nothing is
            // proved either way.
            let Some(slot) = self.credentials.upgrade() else {
                return UNAVAILABLE;
            };
            let Some(credentials) = slot.get() else {
                return UNAVAILABLE;
            };
            // Only a credential under the active enrollment names a session on this Mac; a
            // managed, stale or earlier-enrollment row is not a sighting.
            match credentials.holds_active_credential(session_id).await {
                Ok(true) => complete(1),
                Ok(false) => complete(0),
                Err(_) => UNAVAILABLE,
            }
        })
    }
}
