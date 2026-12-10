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

    /// Offers the Router's own title for `target` (R75, `session-stream/DEL-15`) to the same
    /// lane that orders and numbers the harness's titles, so one owner numbers every title
    /// Central sees for the session. `Err` until Central registration has started, or for a
    /// title Central would not store; the command owner retries.
    pub(crate) fn offer_router_title(
        &self,
        target: &collaboration_protocol::SessionRef,
        title: &str,
    ) -> Result<(), String> {
        let Some(producer) = self.inner.title_producer.get() else {
            return Err("Central registration has not started".to_owned());
        };
        producer
            .observe_provider_title(target, Some(title))
            .map_err(|ignored| ignored.to_string())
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
