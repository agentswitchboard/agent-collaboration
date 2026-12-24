//! Resolve the local projection afresh on each open. Session records carry no local paths.
use claude_account_adapter::{ClaudePoolError, ClaudeSessionCoordinator, NativeClaudeCli};
use collaboration_protocol::SessionRef;
use std::{path::PathBuf, sync::Arc};
use switchboard_session_store::ProviderRegistrationState;
use workspace_ids::WorkspaceId;

#[derive(Clone)]
pub(crate) struct ClaudeWorkspacePlugins {
    pub(crate) coordinator: Arc<ClaudeSessionCoordinator<NativeClaudeCli>>,
    pub(crate) pins: crate::session_account_pin_store::ProviderSessionAccountPinStore,
}

impl ClaudeWorkspacePlugins {
    pub(crate) async fn paths(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<Vec<PathBuf>, ClaudePoolError> {
        let coordinator = self.coordinator.clone();
        let workspace = workspace.clone();
        tokio::task::spawn_blocking(move || {
            coordinator.adapter().workspace_plugin_paths(&workspace)
        })
        .await
        .map_err(|_| ClaudePoolError::WorkerExited)?
        .map_err(Into::into)
    }

    pub(crate) async fn restore_paths(
        &self,
        target: &SessionRef,
    ) -> Result<Vec<PathBuf>, ClaudePoolError> {
        let registration = self
            .pins
            .store
            .lock()
            .await
            .provider_registration_state(target)
            .await
            .map_err(|_| ClaudePoolError::NotLoaded)?;
        match registration {
            Some(ProviderRegistrationState::Registered { attachment, .. })
                if attachment.machine_id == self.pins.machine =>
            {
                self.paths(&attachment.workspace_id).await
            }
            None | Some(ProviderRegistrationState::Legacy) => Ok(Vec::new()),
            Some(
                ProviderRegistrationState::Registered { .. }
                | ProviderRegistrationState::Launched { .. }
                | ProviderRegistrationState::Ended { .. },
            ) => Err(ClaudePoolError::NotLoaded),
        }
    }
}
