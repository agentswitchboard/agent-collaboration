//! What Central knows a local session by, for a caller that asks another service on the
//! session's behalf.

use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationState,
};

use collaboration_protocol::SessionRef;
use tokio::sync::watch;
use workspace_ids::CentralSessionId;

use crate::{ProviderSessionRegistration, RegistrationFailure};

/// Where a local session stands with Central. It carries no secret.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RegisteredSessionScope {
    Registered {
        central_session_id: CentralSessionId,
        attachment: ProviderRegistrationAttachment,
    },
    NotRegistered,
    Ended,
}

impl ProviderSessionRegistration {
    pub async fn registered_session_scope(
        &self,
        session: &SessionRef,
    ) -> Result<RegisteredSessionScope, RegistrationFailure> {
        let state = self
            .store
            .lock()
            .await
            .provider_registration_state(session)
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        Ok(match state {
            Some(ProviderRegistrationState::Registered {
                attachment,
                binding,
            }) => RegisteredSessionScope::Registered {
                central_session_id: binding.central_session_id,
                attachment,
            },
            Some(ProviderRegistrationState::Ended { .. }) => RegisteredSessionScope::Ended,
            Some(
                ProviderRegistrationState::Legacy | ProviderRegistrationState::Launched { .. },
            )
            | None => RegisteredSessionScope::NotRegistered,
        })
    }

    /// Wakes after each committed change of a session's row. Subscribe before the first read.
    pub async fn subscribe_session_rows(&self) -> watch::Receiver<u64> {
        self.store.lock().await.subscribe_commits()
    }
}
