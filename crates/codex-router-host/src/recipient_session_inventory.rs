//! Existing local session sources viewed through the custody inventory port.

use crate::ExternalProviderSupervisor;
pub use crate::recipient_antigravity_inventory::AntigravityCliSessionInventory;
pub use crate::recipient_codex_inventory::CodexSessionInventory;
use crate::recipient_inventory_readability::InventoryReadabilityLog;
pub use crate::recipient_terminal_inventory::ClaudeTerminalSessionInventory;
use collaboration_protocol::ProviderKind;
use collaboration_protocol::{EndpointId, EndpointRef, SessionRef, UuidIdentity};
use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
use std::{future::Future, pin::Pin, sync::Arc};
use switchboard_message_custody::recipient_sessions::{
    DeliveryKind, SavedDelivery, SavedDeliveryRead, SessionId, SessionInventory,
    SessionInventoryAnswer, SessionInventoryPart, SessionInventorySource,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ManagedEndpoint, SavedSessionCommand, SessionDesiredState,
};
use tokio::sync::Mutex;

fn delivery_from_state(state: Option<SessionDesiredState>, kind: DeliveryKind) -> SavedDelivery {
    let command = match kind {
        DeliveryKind::Message => SavedSessionCommand::Message,
        DeliveryKind::Wake => SavedSessionCommand::Wake,
    };
    if state.is_some_and(|saved| saved.authorize(command).is_err()) {
        SavedDelivery::Closed
    } else {
        SavedDelivery::Unrestricted
    }
}

const UNAVAILABLE: SessionInventoryAnswer = SessionInventoryAnswer::AtLeast(0);

const fn complete(at_least: usize) -> SessionInventoryAnswer {
    SessionInventoryAnswer::Complete(at_least)
}

struct EndpointReadability {
    store: InventoryReadabilityLog,
    corrupt_row: InventoryReadabilityLog,
}

impl EndpointReadability {
    const fn new(program: &'static str) -> Self {
        Self {
            store: InventoryReadabilityLog::new(program),
            corrupt_row: InventoryReadabilityLog::new(program),
        }
    }
}

/// The managed sessions of every built-in agent endpoint on this Host.
pub struct ManagedProviderSessionInventory {
    /// Each built-in endpoint, with the source its evidence is reported as.
    endpoints: Vec<(
        EndpointRef,
        SessionInventorySource,
        Arc<EndpointReadability>,
    )>,
    store: Option<Arc<Mutex<ProviderOperationStore>>>,
    supervisor: Option<Arc<ExternalProviderSupervisor>>,
}

impl ManagedProviderSessionInventory {
    pub fn new(
        service_id: UuidIdentity,
        store: Option<Arc<Mutex<ProviderOperationStore>>>,
        supervisor: Option<Arc<ExternalProviderSupervisor>>,
    ) -> Result<Self, collaboration_protocol::IdentityError> {
        let mut endpoints = ProviderKind::ALL
            .into_iter()
            .map(|provider| {
                let endpoint = EndpointRef {
                    service_id: service_id.clone(),
                    endpoint_id: EndpointId::try_from(provider.canonical_endpoint_id().to_owned())?,
                };
                let (source, program) = match provider {
                    ProviderKind::ClaudeCode => {
                        (SessionInventorySource::ManagedClaude, "managed_claude")
                    }
                    ProviderKind::Antigravity => (
                        SessionInventorySource::ManagedAntigravity,
                        "managed_antigravity",
                    ),
                    ProviderKind::Cursor => (SessionInventorySource::Independent, "managed_cursor"),
                };
                Ok((
                    endpoint,
                    source,
                    Arc::new(EndpointReadability::new(program)),
                ))
            })
            .collect::<Result<Vec<_>, collaboration_protocol::IdentityError>>()?;
        endpoints.push((
            EndpointRef {
                service_id,
                endpoint_id: EndpointId::try_from(ManagedEndpoint::CodexLocal.as_str().to_owned())?,
            },
            SessionInventorySource::ManagedCodex,
            Arc::new(EndpointReadability::new("managed_codex")),
        ));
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
        readability: Arc<EndpointReadability>,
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
        let timeout_readability = Arc::clone(&readability);
        SessionInventoryPart {
            source,
            observed,
            read: Box::pin(async move {
                let Some(store) = &self.store else {
                    readability.store.record_unreadable("store_unconfigured");
                    return observed;
                };
                match store.lock().await.session_record(&target).await {
                    Ok(record) => {
                        readability.store.record_readable();
                        complete(usize::from(owner_knows || record.is_some()))
                    }
                    Err(
                        switchboard_session_store::ProviderOperationStoreError::InvalidRecord
                        | switchboard_session_store::ProviderOperationStoreError::InvalidIdentity,
                    ) => {
                        readability.store.record_readable();
                        readability
                            .corrupt_row
                            .record_unreadable("corrupt_session_record");
                        observed
                    }
                    Err(_) => {
                        readability.store.record_unreadable("store_read_failed");
                        observed
                    }
                }
            }),
            on_timeout: Some(Box::new(move || {
                timeout_readability
                    .store
                    .record_unreadable("no_answer_in_time");
            })),
        }
    }

    fn endpoint_parts(&self, session_id: &SessionId) -> Option<Vec<SessionInventoryPart<'_>>> {
        let session_id =
            collaboration_protocol::SessionId::try_from(session_id.as_str().to_owned()).ok()?;
        Some(
            self.endpoints
                .iter()
                .map(|(endpoint, source, readability)| {
                    let target = SessionRef {
                        endpoint: endpoint.clone(),
                        session_id: session_id.clone(),
                    };
                    self.lookup_endpoint(target, *source, Arc::clone(readability))
                })
                .collect(),
        )
    }
}

impl SessionInventory for ManagedProviderSessionInventory {
    fn saved_delivery<'a>(
        &'a self,
        id: &'a SessionId,
        kind: DeliveryKind,
    ) -> SavedDeliveryRead<'a> {
        Box::pin(async move {
            let Some(store) = &self.store else {
                // No managed endpoint is installed on this Host.
                return SavedDelivery::Unrestricted;
            };
            store
                .lock()
                .await
                .session_desired_state_by_id(id)
                .await
                .map_or(SavedDelivery::Unavailable, |state| {
                    delivery_from_state(state, kind)
                })
        })
    }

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
                on_timeout: None,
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
    readability: InventoryReadabilityLog,
}

impl AdmittedInteractiveSessionInventory {
    pub fn new(
        credentials: std::sync::Weak<
            std::sync::OnceLock<switchboard_session_registration::InteractiveSessionCredentials>,
        >,
    ) -> Self {
        Self {
            credentials,
            readability: InventoryReadabilityLog::new("admitted_interactive"),
        }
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
    fn saved_delivery<'a>(
        &'a self,
        id: &'a SessionId,
        kind: DeliveryKind,
    ) -> SavedDeliveryRead<'a> {
        Box::pin(async move {
            let Some(slot) = self.credentials.upgrade() else {
                return SavedDelivery::Unavailable;
            };
            let Some(credentials) = slot.get() else {
                return SavedDelivery::Unavailable;
            };
            credentials
                .session_desired_state_by_id(id)
                .await
                .map_or(SavedDelivery::Unavailable, |state| {
                    delivery_from_state(state, kind)
                })
        })
    }

    fn lookup_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = SessionInventoryAnswer> + Send + 'lookup>> {
        Box::pin(async move {
            // Before startup installs the store, or once the Host retires it, nothing is
            // proved either way.
            let Some(slot) = self.credentials.upgrade() else {
                self.readability.record_unreadable("credentials_not_ready");
                return UNAVAILABLE;
            };
            let Some(credentials) = slot.get() else {
                self.readability.record_unreadable("credentials_not_ready");
                return UNAVAILABLE;
            };
            // Only a credential under the active enrollment names a session on this Mac; a
            // managed, stale or earlier-enrollment row is not a sighting.
            match credentials.holds_active_credential(session_id).await {
                Ok(true) => {
                    self.readability.record_readable();
                    complete(1)
                }
                Ok(false) => {
                    self.readability.record_readable();
                    complete(0)
                }
                Err(_) => {
                    self.readability
                        .record_unreadable("credentials_read_failed");
                    UNAVAILABLE
                }
            }
        })
    }

    fn lookup_parts<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
        _deadline: Option<router_clock::ClockInstant>,
    ) -> Vec<SessionInventoryPart<'lookup>> {
        vec![SessionInventoryPart {
            source: SessionInventorySource::AdmittedInteractive,
            observed: UNAVAILABLE,
            read: self.lookup_session(session_id),
            on_timeout: Some(Box::new(move || {
                self.readability.record_unreadable("no_answer_in_time");
            })),
        }]
    }
}
