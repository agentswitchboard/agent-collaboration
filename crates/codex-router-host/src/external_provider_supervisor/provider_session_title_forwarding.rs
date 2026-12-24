//! Forward each provider session's title from the hub the supervisor's
//! sessions publish to, to the Central title producer (`sessions/DEL-22`,
//! R57). The hub decides the title; the producer orders and sends it.

use super::{HostServices, HostSupervisor};
use std::sync::{Arc, Weak};
use switchboard_session_events::{
    ProviderSessionEventHub, SessionLogWriter, SessionTitleObserver, session_log_key,
};
use switchboard_session_registration::{
    ManualTitleCheck, ManualTitleCheckError, ManualTitleOwnership, ProviderSessionRegistration,
    SessionTitleProducer,
};

/// Reads a person's rename from the Router's session log, which keeps one title per renamed
/// session and no provider title.
struct SessionLogTitleOwnership {
    log: Arc<SessionLogWriter>,
}

impl ManualTitleOwnership for SessionLogTitleOwnership {
    fn has_manual_title<'call>(
        &'call self,
        target: &'call collaboration_protocol::SessionRef,
    ) -> ManualTitleCheck<'call> {
        Box::pin(async move {
            let board = collaboration_protocol::ProviderIdentity::session_to_board(target)
                .map_err(|_| ManualTitleCheckError::Unavailable)?;
            match self.log.latest_title(&session_log_key(&board)).await {
                Ok(rename) => Ok(rename.is_some()),
                Err(unread) => {
                    tracing::debug!(%unread, ?target, "session renames could not be read");
                    Err(ManualTitleCheckError::Unavailable)
                }
            }
        })
    }
}

impl super::core::controller_ports::SessionTitleSinkPort for HostServices {
    fn publish<'a>(
        &'a self,
        target: &'a collaboration_protocol::SessionRef,
        title: &'a str,
    ) -> futures_util::future::BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let Some(producer) = self.title_producer.get() else {
                return Err("Central registration has not started".to_owned());
            };
            producer
                .publish_router_title(target, title)
                .await
                .map_err(|error| error.to_string())
        })
    }
}
struct SupervisorTitleForwarding {
    supervisor: Weak<HostServices>,
}

impl SessionTitleObserver for SupervisorTitleForwarding {
    fn title_changed(&self, session: &message_board::SessionRef, title: Option<&str>) {
        let Some(supervisor) = self.supervisor.upgrade() else {
            return;
        };
        let Some(producer) = supervisor.title_producer.get() else {
            tracing::debug!(
                ?session,
                "provider title seen before Central registration started"
            );
            return;
        };
        let Ok(target) = crate::provider_session_command_port::protocol_session(session) else {
            tracing::debug!(
                ?session,
                "provider title for a session outside the protocol"
            );
            return;
        };
        if let Err(ignored) = producer.observe_provider_title(&target, title) {
            tracing::debug!(%ignored, ?session, "provider title not projected to Central");
        }
    }
}

impl HostSupervisor {
    /// Builder wiring: `hub` is the hub this supervisor's session owners
    /// publish to.
    pub(super) fn forward_session_titles_from(&self, hub: &ProviderSessionEventHub) {
        let forwarding = Arc::new(SupervisorTitleForwarding {
            supervisor: Arc::downgrade(&self.services),
        });
        if !hub.install_title_observer(forwarding) {
            tracing::warn!("the provider event hub already forwards titles to another supervisor");
        }
    }

    /// Starts sending titles to Central once its registrar is composed. Its
    /// lanes stop with Central registration, and ask the hub's session log
    /// whether a person renamed a session before sending a provider's title.
    pub(super) fn start_session_title_producer(&self, registrar: &ProviderSessionRegistration) {
        self.services.title_producer.get_or_init(|| {
            let producer = SessionTitleProducer::new(
                registrar.clone(),
                self.services.operation_tasks.clone(),
                self.services.central_registration_stop.clone(),
            );
            match self.services.owner_hub.session_log() {
                Some(log) => {
                    producer.with_manual_title_ownership(Arc::new(SessionLogTitleOwnership {
                        log: Arc::clone(log),
                    }))
                }
                None => producer,
            }
        });
    }
}

#[cfg(test)]
#[path = "router_title_central_fixture.rs"]
mod router_title_central_fixture;

#[cfg(test)]
#[path = "router_title_run_fixture.rs"]
mod router_title_run_fixture;

#[cfg(test)]
#[path = "router_title_fence_fixture.rs"]
mod router_title_fence_fixture;

#[cfg(test)]
#[path = "router_title_fence_test.rs"]
mod router_title_fence_tests;

#[cfg(test)]
#[path = "router_title_settlement_test.rs"]
mod router_title_settlement_tests;

#[cfg(test)]
#[path = "router_title_durability_test.rs"]
mod router_title_durability_tests;
