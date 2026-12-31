//! Project committed registrations into the session log without holding either store lock.
use std::{future::Future, pin::Pin, sync::Arc};

use collaboration_protocol::SessionRef;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationState,
};
use workspace_ids::{CentralSessionId, WorkspaceId};

use crate::{InteractiveSessionCredentials, ProviderSessionRegistration};

pub trait SessionHeaderRecorder: Send + Sync {
    fn ensure_registered_session<'call>(
        &'call self,
        target: &'call SessionRef,
        central_session_id: &'call CentralSessionId,
        workspace_id: &'call WorkspaceId,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'call>>;
}

// Central has committed. A later load or startup can retry the local projection.
pub(super) async fn record_header(
    recorder: &dyn SessionHeaderRecorder,
    target: &SessionRef,
    central_session_id: &CentralSessionId,
    workspace_id: &WorkspaceId,
) {
    if let Err(error) = recorder
        .ensure_registered_session(target, central_session_id, workspace_id)
        .await
    {
        tracing::warn!(%error, %central_session_id, "could not record registered session header");
    }
}

impl ProviderSessionRegistration {
    #[must_use]
    pub fn with_session_header_recorder(
        mut self,
        recorder: Arc<dyn SessionHeaderRecorder>,
    ) -> Self {
        self.session_header = Some(recorder);
        self
    }

    pub(super) async fn ensure_session_header(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        central_session_id: &CentralSessionId,
    ) {
        if let Some(recorder) = &self.session_header {
            record_header(
                recorder.as_ref(),
                target,
                central_session_id,
                &attachment.workspace_id,
            )
            .await;
        }
    }

    pub(super) async fn ensure_header_if_registered(&self, target: &SessionRef) {
        if self.session_header.is_none() {
            return;
        }
        if let Some((attachment, central)) = self.local_records.lookup(target) {
            self.ensure_session_header(target, &attachment, &central)
                .await;
            return;
        }
        let state = self
            .store
            .lock()
            .await
            .provider_registration_state(target)
            .await;
        match state {
            Ok(Some(ProviderRegistrationState::Registered {
                attachment,
                binding,
            })) => {
                self.ensure_session_header(target, &attachment, &binding.central_session_id)
                    .await;
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(?error, "could not look up registration for session header")
            }
        }
    }

    /// The interactive-session credentials view over this registrar's own stores.
    pub(super) fn interactive_sessions(&self) -> InteractiveSessionCredentials {
        let credentials = InteractiveSessionCredentials::new(
            self.calls.clone(),
            self.custody.clone(),
            Arc::clone(&self.credentials),
            Some(Arc::clone(&self.store)),
            Arc::clone(&self.clock),
        );
        match &self.session_header {
            Some(recorder) => credentials.with_session_header_recorder(recorder.clone()),
            None => credentials,
        }
    }
}
