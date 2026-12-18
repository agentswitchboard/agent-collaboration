//! Read-only selection, approval polling and paged local preference operations.
use crate::{
    AdmissionSelection, WorkspaceAction, WorkspaceCursor, WorkspaceEntry, WorkspacePage,
    WorkspaceReply,
};
use crate::{
    InteractiveHarness, InteractiveSessionAdmissionService, ResolvedWorkspace,
    SessionApprovalSummary, WorkspacePreferences, WorkspaceSelectionError as Error,
    WorkspaceSource,
    machine_workspace_read::{link_error, read_allowed},
    session_workspace_resolution::{resolve_new, select_workspace},
};
use std::hash::{DefaultHasher, Hash, Hasher};
use switchboard_message_system::workspace_default_store::{
    CanonicalFolder, ClearDefault, WorkspaceDefaultScope,
};
use workspace_ids::WorkspaceId;

async fn canonical(folder: &str) -> Result<std::path::PathBuf, Error> {
    let path = tokio::fs::canonicalize(folder)
        .await
        .map_err(|_| Error::InvalidFolder)?;
    if path.to_str() != Some(folder)
        || !tokio::fs::metadata(&path)
            .await
            .is_ok_and(|meta| meta.is_dir())
    {
        return Err(Error::InvalidFolder);
    }
    Ok(path)
}
async fn scope(folder: Option<String>) -> Result<WorkspaceDefaultScope, Error> {
    match folder {
        None => Ok(WorkspaceDefaultScope::Mac),
        Some(folder) => {
            canonical(&folder).await?;
            CanonicalFolder::try_from(folder)
                .map(WorkspaceDefaultScope::Folder)
                .map_err(|_| Error::InvalidFolder)
        }
    }
}

impl InteractiveSessionAdmissionService {
    #[must_use]
    pub fn with_workspace_preferences(mut self, preferences: WorkspacePreferences) -> Self {
        self.preferences = Some(preferences);
        self
    }

    pub async fn workspace_action(
        &self,
        action: WorkspaceAction,
    ) -> Result<WorkspaceReply, String> {
        let credentials = self
            .credentials
            .get()
            .ok_or_else(|| crate::InteractiveAdmissionRefusal::NotReady.to_string())?;
        if self.retired.is_cancelled() {
            return Err(crate::InteractiveAdmissionRefusal::Retired.to_string());
        }
        let calls = &credentials.calls;
        let clock = credentials.clock.as_ref();
        let registered = || calls.registered_link().map_err(|r| link_error(r.status));
        let result = match action {
            WorkspaceAction::Select {
                session_id,
                harness,
                workspace_id,
                approval_id,
                cwd,
            } => {
                let harness =
                    InteractiveHarness::parse(&harness).map_err(|error| error.to_string())?;
                let session = self
                    .session_ref(harness, &session_id)
                    .map_err(|error| error.to_string())?;
                if approval_id.is_none()
                    && let Some(selection) = credentials
                        .local_choice(&session, harness, workspace_id.as_ref())
                        .await
                        .map_err(|error| error.to_string())?
                {
                    return Ok(WorkspaceReply::Selected { selection });
                }
                let link = registered().map_err(|error| error.to_string())?;
                let choice = if let Some(id) = approval_id {
                    let agent = session_id.try_into().map_err(|_| "invalid chat ID")?;
                    let card = credentials
                        .read_admission_card(&link, &id, &agent, harness, workspace_id.as_ref())
                        .await
                        .map_err(|error| error.to_string())?;
                    ResolvedWorkspace {
                        workspace_id: card.workspace_id,
                        workspace_source: WorkspaceSource::Approval,
                    }
                } else if let Some(workspace_id) = workspace_id {
                    ResolvedWorkspace {
                        workspace_id,
                        workspace_source: WorkspaceSource::Explicit,
                    }
                } else {
                    match resolve_new(calls, &link, self.preferences.as_ref(), &cwd, clock).await {
                        Ok(choice) => choice,
                        Err(reason) => return Ok(WorkspaceReply::Refused { reason }),
                    }
                };
                Ok(WorkspaceReply::Selected {
                    selection: AdmissionSelection::new(link.enrollment(), choice),
                })
            }
            WorkspaceAction::Poll {
                session_id,
                harness,
                workspace_id,
                approval_id,
            } => {
                let harness =
                    InteractiveHarness::parse(&harness).map_err(|error| error.to_string())?;
                let agent = session_id.try_into().map_err(|_| "invalid chat ID")?;
                let link = match registered() {
                    Ok(link) => link,
                    Err(reason) => return Ok(WorkspaceReply::Refused { reason }),
                };
                let record = match credentials
                    .read_admission_card(&link, &approval_id, &agent, harness, Some(&workspace_id))
                    .await
                {
                    Ok(record) => record,
                    Err(crate::InteractiveAdmissionFailure::Selection(reason)) => {
                        return Ok(WorkspaceReply::Refused { reason });
                    }
                    Err(error) => return Err(error.to_string()),
                };
                Ok(WorkspaceReply::Approval {
                    approval: SessionApprovalSummary::from(&record),
                })
            }
            action => self.default_workspace_action(credentials, action).await,
        };
        Ok(result.unwrap_or_else(|reason| WorkspaceReply::Refused { reason }))
    }

    async fn default_workspace_action(
        &self,
        credentials: &crate::InteractiveSessionCredentials,
        action: WorkspaceAction,
    ) -> Result<WorkspaceReply, Error> {
        let preferences = self.preferences.as_ref().ok_or(Error::Storage)?;
        let calls = &credentials.calls;
        let clock = credentials.clock.as_ref();
        let _guard = self.admissions.lock().await;
        if self.retired.is_cancelled() {
            return Err(Error::Stopping);
        }
        if let WorkspaceAction::Clear { folder } = action {
            let scope = scope(folder).await?;
            let cleared = preferences
                .store()
                .await?
                .lock()
                .await
                .clear(&scope)
                .await
                .map_err(|_| Error::Storage)?;
            return Ok(match cleared {
                ClearDefault::Cleared => WorkspaceReply::Cleared {},
                ClearDefault::NotSet => WorkspaceReply::NotSet {},
            });
        }
        let link = calls.registered_link().map_err(|r| link_error(r.status))?;
        let allowed = read_allowed(calls, &link, clock).await?;
        let mut store = preferences.store().await?.lock().await;
        match action {
            WorkspaceAction::Set {
                folder,
                workspace_id,
            } => {
                let scope = scope(folder).await?;
                if !allowed
                    .iter()
                    .any(|choice| choice.workspace_id == workspace_id)
                {
                    return Err(Error::DefaultNotAllowed {
                        allowed_count: allowed.len(),
                        hint: crate::WorkspaceHint::Show,
                    });
                }
                if self.retired.is_cancelled() {
                    return Err(Error::Stopping);
                }
                if calls.registered_link().as_ref().ok() != Some(&link) {
                    return Err(Error::EnrollmentMismatch);
                }
                store
                    .set(&scope, &workspace_id, clock.utc_now())
                    .await
                    .map_err(|_| Error::Storage)?;
                Ok(WorkspaceReply::Set {})
            }
            WorkspaceAction::Show { folder, cursor } => {
                let path = canonical(&folder).await?;
                let defaults = store.read().await.map_err(|_| Error::Storage)?;
                let selection = select_workspace(&allowed, &defaults, preferences.legacy(), &path);
                let mut hash = DefaultHasher::new();
                let enrollment = link.enrollment();
                (
                    enrollment.organization_id.as_str(),
                    enrollment.machine_id.as_str(),
                    enrollment.enrollment_id.as_str(),
                    folder,
                    preferences.legacy(),
                )
                    .hash(&mut hash);
                defaults
                    .mac
                    .as_ref()
                    .map(WorkspaceId::as_str)
                    .hash(&mut hash);
                let mut entries = Vec::new();
                for choice in allowed {
                    (choice.workspace_id.as_str(), choice.name.as_str()).hash(&mut hash);
                    entries.push(WorkspaceEntry::Allowed {
                        workspace_id: choice.workspace_id,
                        name: choice.name.into(),
                    });
                }
                entries.len().hash(&mut hash);
                for (folder, workspace_id) in defaults.folders {
                    (folder.as_str(), workspace_id.as_str()).hash(&mut hash);
                    entries.push(WorkspaceEntry::Folder {
                        folder: folder.as_str().to_owned(),
                        workspace_id,
                    });
                }
                let snapshot = format!("{:016x}", hash.finish());
                let total = entries.len();
                let offset = match cursor {
                    None => 0,
                    Some(value)
                        if value.snapshot == snapshot
                            && value.offset > 0
                            && value.offset < total
                            && value.offset.is_multiple_of(8) =>
                    {
                        value.offset
                    }
                    Some(_) => return Err(Error::DirectoryInvalid),
                };
                // Eight maximally escaped macOS paths leave space for the echoed request and snapshot.
                let end = (offset + 8).min(total);
                let next = (end < total).then(|| WorkspaceCursor {
                    snapshot: snapshot.clone(),
                    offset: end,
                });
                Ok(WorkspaceReply::Page {
                    page: WorkspacePage {
                        snapshot,
                        offset,
                        total,
                        entries: entries.drain(offset..end).collect(),
                        mac_default: defaults.mac,
                        selection,
                        next,
                    },
                })
            }
            _ => Err(Error::DirectoryInvalid),
        }
    }
}
