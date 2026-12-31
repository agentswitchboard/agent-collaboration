//! Capture the connection-scoped provider auth update without private fields.

use std::sync::Arc;

use agent_client_protocol::{Agent, ConnectionTo, Dispatch, Error, HandleDispatchFrom, Handled};
use provider_session_machines::harness_lifecycle::CallbackAdmission;
use session_event_model::ProviderAuthStatus;
use tokio::sync::RwLock;

use crate::{SessionEventSink, owner_wire::OwnerAcpWire};

pub(super) struct ProviderAuthStatusHandler {
    behavior: Arc<dyn crate::ProviderBehavior>,
    auth_status: Arc<RwLock<ProviderAuthStatus>>,
    wire: Arc<OwnerAcpWire>,
    event_sink: Arc<dyn SessionEventSink>,
}

impl ProviderAuthStatusHandler {
    pub(super) fn new(
        behavior: Arc<dyn crate::ProviderBehavior>,
        auth_status: Arc<RwLock<ProviderAuthStatus>>,
        wire: Arc<OwnerAcpWire>,
        event_sink: Arc<dyn SessionEventSink>,
    ) -> Self {
        Self {
            behavior,
            auth_status,
            wire,
            event_sink,
        }
    }
}

impl HandleDispatchFrom<Agent> for ProviderAuthStatusHandler {
    async fn handle_dispatch_from(
        &mut self,
        message: Dispatch,
        _connection: ConnectionTo<Agent>,
    ) -> Result<Handled<Dispatch>, Error> {
        let Dispatch::Notification(notification) = message else {
            return Ok(Handled::No {
                message,
                retry: false,
            });
        };
        let Some(status) = self
            .behavior
            .decode_connection_auth_status(notification.method(), notification.params())
        else {
            return Ok(Handled::No {
                message: Dispatch::Notification(notification),
                retry: false,
            });
        };
        *self.auth_status.write().await = status.clone();
        // Connection-wide: the agent's auth status belongs to the connection,
        // so it reaches every session's report, whatever its run.
        let (owners, unbound_sessions) = self.wire.auth_observation_targets();
        for owner in owners {
            if owner.report_connection_auth(status.clone()) == CallbackAdmission::Unavailable {
                tracing::debug!("a session did not accept its auth status update");
            }
        }
        for session_id in unbound_sessions {
            if self
                .event_sink
                .publish_connection_auth(&session_id, status.clone())
                .is_err()
            {
                tracing::debug!("a session did not accept its auth status update");
            }
        }
        Ok(Handled::Yes)
    }

    fn describe_chain(&self) -> impl std::fmt::Debug {
        "ProviderAuthStatusHandler"
    }
}
