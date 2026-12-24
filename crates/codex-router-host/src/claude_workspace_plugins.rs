//! Resolve the local projection afresh on each open. Session records carry no local paths.
use claude_account_adapter::{ClaudeSessionCoordinator, NativeClaudeCli};
use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use std::{path::PathBuf, sync::Arc};
use switchboard_harness_controller::session_authority::{
    WorkspacePluginResolver, WorkspacePluginsUnavailable,
};
use switchboard_session_store_contracts::ProviderRegistrationState;
use workspace_ids::WorkspaceId;

#[derive(Clone)]
pub(crate) struct ClaudeWorkspacePlugins {
    pub(crate) coordinator: Arc<ClaudeSessionCoordinator<NativeClaudeCli>>,
    pub(crate) pins: crate::session_account_pin_store::ProviderSessionAccountPinStore,
}

impl WorkspacePluginResolver for ClaudeWorkspacePlugins {
    fn paths<'a>(
        &'a self,
        workspace: &'a WorkspaceId,
    ) -> BoxFuture<'a, Result<Vec<PathBuf>, WorkspacePluginsUnavailable>> {
        Box::pin(async move {
            let coordinator = self.coordinator.clone();
            let workspace = workspace.clone();
            tokio::task::spawn_blocking(move || {
                coordinator.adapter().workspace_plugin_paths(&workspace)
            })
            .await
            .map_err(|_| WorkspacePluginsUnavailable)?
            .map_err(|_| WorkspacePluginsUnavailable)
        })
    }

    fn restore_paths<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> BoxFuture<'a, Result<Vec<PathBuf>, WorkspacePluginsUnavailable>> {
        Box::pin(async move {
            let registration = self
                .pins
                .store
                .lock()
                .await
                .provider_registration_state(target)
                .await
                .map_err(|_| WorkspacePluginsUnavailable)?;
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
                ) => Err(WorkspacePluginsUnavailable),
            }
        })
    }
}
