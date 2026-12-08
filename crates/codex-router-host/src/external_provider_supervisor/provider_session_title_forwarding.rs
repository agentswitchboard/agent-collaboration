//! Forward each provider session's title from the hub the supervisor's
//! sessions publish to, to the Central title producer (`sessions/DEL-22`,
//! R57). The hub decides the title; the producer orders and sends it.

use super::{ExternalProviderSupervisor, SupervisorInner};
use std::sync::{Arc, Weak};
use switchboard_session_events::{ProviderSessionEventHub, SessionTitleObserver};
use switchboard_session_registration::{ProviderSessionRegistration, SessionTitleProducer};

struct SupervisorTitleForwarding {
    supervisor: Weak<SupervisorInner>,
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

impl ExternalProviderSupervisor {
    /// Builder wiring: `hub` is the hub this supervisor's session owners
    /// publish to.
    pub(super) fn forward_session_titles_from(&self, hub: &ProviderSessionEventHub) {
        let forwarding = Arc::new(SupervisorTitleForwarding {
            supervisor: Arc::downgrade(&self.inner),
        });
        if !hub.install_title_observer(forwarding) {
            tracing::warn!("the provider event hub already forwards titles to another supervisor");
        }
    }

    /// Starts sending titles to Central once its registrar is composed. Its
    /// lanes stop with Central registration.
    pub(super) fn start_session_title_producer(&self, registrar: &ProviderSessionRegistration) {
        self.inner.title_producer.get_or_init(|| {
            SessionTitleProducer::new(
                registrar.clone(),
                self.inner.operation_tasks.clone(),
                self.inner.central_registration_stop.clone(),
            )
        });
    }
}
