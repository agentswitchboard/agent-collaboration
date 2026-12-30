//! Selection is a preference, never authority. Only a new chat or operator start resolves it.
use crate::{ResolvedWorkspace, WorkspaceSource};
use crate::{WorkspaceSelectionError, machine_workspace_read::read_allowed};
use central_link_protocol::machine_workspaces_rpc::MachineWorkspace;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_message_system::{
    CentralWorkPort, MACHINE_LOCAL_DATABASE, RegisteredWorkLink,
    workspace_default_store::{WorkspaceDefaultStore, WorkspaceDefaults},
};
use tokio::sync::{Mutex, OnceCell};

#[derive(Clone)]
pub struct WorkspacePreferences {
    path: PathBuf,
    legacy: bool,
    store: Arc<OnceCell<Mutex<WorkspaceDefaultStore>>>,
}
impl WorkspacePreferences {
    #[must_use]
    pub fn new(root: &Path, legacy: bool) -> Self {
        Self {
            path: root.join(MACHINE_LOCAL_DATABASE),
            legacy,
            store: Arc::default(),
        }
    }
    pub(crate) async fn store(
        &self,
    ) -> Result<&Mutex<WorkspaceDefaultStore>, WorkspaceSelectionError> {
        self.store
            .get_or_try_init(|| async {
                WorkspaceDefaultStore::open(&self.path)
                    .await
                    .map(Mutex::new)
                    .map_err(|_| WorkspaceSelectionError::Storage)
            })
            .await
    }
    pub(crate) fn legacy(&self) -> bool {
        self.legacy
    }
}

pub(crate) fn select_workspace(
    allowed: &[MachineWorkspace],
    defaults: &WorkspaceDefaults,
    legacy: bool,
    cwd: &Path,
) -> Result<ResolvedWorkspace, WorkspaceSelectionError> {
    use WorkspaceSelectionError as Error;
    use WorkspaceSource as Source;
    let allowed_count = allowed.len();
    match allowed {
        [] => return Err(Error::NoAllowedWorkspace),
        [single] => {
            return Ok(ResolvedWorkspace {
                workspace_id: single.workspace_id.clone(),
                workspace_source: Source::SingleAllowed,
            });
        }
        _ if legacy => return Err(Error::LegacySettingsSection),
        _ => {}
    }
    let (workspace_id, workspace_source) = defaults
        .folders
        .iter()
        .filter(|(folder, _)| cwd.starts_with(folder.as_str()))
        .max_by_key(|(folder, _)| Path::new(folder.as_str()).components().count())
        .map(|(_, workspace)| (workspace, Source::FolderDefault))
        .or_else(|| {
            defaults
                .mac
                .as_ref()
                .map(|workspace| (workspace, Source::MacDefault))
        })
        .ok_or(Error::Ambiguous {
            allowed_count,
            hint: crate::WorkspaceHint::Show,
        })?;
    if !allowed
        .iter()
        .any(|choice| &choice.workspace_id == workspace_id)
    {
        return Err(Error::DefaultNotAllowed {
            allowed_count,
            hint: crate::WorkspaceHint::Show,
        });
    }
    Ok(ResolvedWorkspace {
        workspace_id: workspace_id.clone(),
        workspace_source,
    })
}

pub(crate) async fn resolve_new(
    calls: &CentralWorkPort,
    link: &RegisteredWorkLink,
    preferences: Option<&WorkspacePreferences>,
    cwd: &str,
    clock: &dyn router_clock::RuntimeClock,
) -> Result<ResolvedWorkspace, WorkspaceSelectionError> {
    let allowed = read_allowed(calls, link, clock).await?;
    let legacy = preferences.is_some_and(WorkspacePreferences::legacy);
    let defaults = if allowed.len() > 1 && !legacy {
        preferences
            .ok_or(WorkspaceSelectionError::Storage)?
            .store()
            .await?
            .lock()
            .await
            .read_complete()
            .await
            .map_err(|_| WorkspaceSelectionError::Storage)?
    } else {
        WorkspaceDefaults::default()
    };
    let canonical = tokio::fs::canonicalize(cwd)
        .await
        .map_err(|_| WorkspaceSelectionError::InvalidFolder)?;
    if !tokio::fs::metadata(&canonical)
        .await
        .is_ok_and(|metadata| metadata.is_dir())
    {
        return Err(WorkspaceSelectionError::InvalidFolder);
    }
    select_workspace(&allowed, &defaults, legacy, &canonical)
}

#[cfg(test)]
#[path = "session_workspace_resolution_test.rs"]
mod tests;
