//! Inspect one durable provider Session with its live connection observations.

use super::ExternalProviderSupervisor;
use collaboration_protocol::{
    ProviderConfigOptionView, ProviderConfigValueView, ProviderHistoryAvailability,
    ProviderInspectFailure, ProviderInspectFailureKind, ProviderSessionInspectRequest,
    ProviderSessionInspectResult, ProviderSessionState, ProviderSettingChoiceView,
    ProviderSettingsCatalogView, SessionRef,
};
use session_event_model::SessionState;

pub(crate) async fn inspect(
    supervisor: &ExternalProviderSupervisor,
    request: ProviderSessionInspectRequest,
) -> Result<ProviderSessionInspectResult, ProviderInspectFailure> {
    let target = request.target;
    let entry = supervisor
        .inner
        .endpoints
        .get(&target.endpoint)
        .ok_or_else(|| failure(ProviderInspectFailureKind::NotFound, &target))?;
    use provider_session_machines::session_owner::{HistoryAvailability, ObservedSetting};
    let record = router_clock::timeout(
        supervisor.inner.clock.as_ref(),
        std::time::Duration::from_secs(10),
        async {
            supervisor
                .inner
                .store
                .lock()
                .await
                .session_record(&target)
                .await
        },
    )
    .await
    .map_err(|_| failure(ProviderInspectFailureKind::Unavailable, &target))?
    .map_err(|_| failure(ProviderInspectFailureKind::Unavailable, &target))?
    .ok_or_else(|| failure(ProviderInspectFailureKind::NotFound, &target))?;
    use switchboard_session_store_contracts::SessionDesiredState;
    let binding = if record.desired_state == SessionDesiredState::Open {
        supervisor
            .inner
            .ensure_session_pin(&target)
            .await
            .map_err(|_| failure(ProviderInspectFailureKind::Unavailable, &target))?;
        supervisor
            .inner
            .for_session(&target)
            .filter(|door| !door.retirement.is_cancelled())
    } else {
        None
    };
    let snapshot = supervisor.owner_session_snapshot(&target);
    let capabilities = match snapshot
        .as_ref()
        .and_then(|owner| owner.projection.capabilities.clone())
    {
        Some(report) => report,
        None => match binding {
            Some(door) => {
                door.connection
                    .capabilities(supervisor.observed_capabilities(&target))
                    .await
            }
            None => Default::default(),
        },
    };
    let catalog = supervisor.owner_session_catalog(&target).await;
    let confirmed_mode = snapshot.as_ref().and_then(|owner| {
        match &owner
            .settings
            .get(&provider_session_machines::ProviderSettingKind::Mode)?
            .value
        {
            ObservedSetting::Confirmed(value) => Some(value.0.clone()),
            ObservedSetting::LastConfirmed(_) | ObservedSetting::Unknown => None,
        }
    });
    let fast = snapshot
        .as_ref()
        .and_then(|owner| super::provider_settings_control::snapshot_settings(owner).fast)
        .map(crate::provider_operation_settlement::provider_fast_state);
    let state = match record.desired_state {
        SessionDesiredState::Closed { .. } => SessionState::Closed,
        SessionDesiredState::Archived => SessionState::Archived,
        SessionDesiredState::Open => snapshot.as_ref().map_or(SessionState::Unloaded, |owner| {
            owner.projection.state.clone()
        }),
    };
    let history = if snapshot
        .as_ref()
        .is_some_and(|owner| owner.history == HistoryAvailability::Available)
    {
        ProviderHistoryAvailability::Available
    } else {
        ProviderHistoryAvailability::HistoryUnavailable
    };
    let work_roots = effective_work_roots(&entry.work_roots(), &record);
    let requested_mode = record.resume.requested_mode.or_else(|| {
        entry
            .requested_modes
            .requested_mode(&String::from(target.session_id.clone()))
            .requested_mode
    });
    let provider = supervisor.provider_kind_for(&target.endpoint);
    let waiting = match collaboration_protocol::ProviderIdentity::session_to_board(&target) {
        Ok(board) => supervisor.inner.owner_hub.is_waiting_approval(&board).await,
        Err(_) => false,
    };
    Ok(ProviderSessionInspectResult {
        target,
        state: state_tag(state, waiting),
        capabilities,
        history,
        settings_catalog: catalog
            .as_ref()
            .map(|catalog| catalog_view(catalog, confirmed_mode, provider)),
        requested_mode,
        mode_reason: snapshot
            .as_ref()
            .and_then(|owner| owner.mode_reason)
            .map(crate::provider_operation_settlement::provider_mode_reason),
        fast,
        work_roots,
    })
}

/// The folders this session works in, rebuilt from its record the way its
/// create and every restore build them: the working folder, the scratch
/// folder, then its work roots.
fn effective_work_roots(
    configured: &crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
    record: &switchboard_session_store_contracts::ProviderSessionRecord,
) -> Vec<String> {
    let setup = crate::provider_session_setup::restore_setup(
        configured,
        std::path::PathBuf::from(String::from(record.working_directory.clone())),
        record.requested_policy.access,
        &record.resume,
    );
    existing_folders_once(
        std::iter::once(setup.cwd)
            .chain(setup.scratch_folder)
            .chain(setup.work_roots.roots),
    )
}

/// The folders among `roots` that exist on this computer, canonical, once
/// each in order. A missing root, or one that is not a folder, is left out.
fn existing_folders_once(roots: impl Iterator<Item = std::path::PathBuf>) -> Vec<String> {
    let mut folders = Vec::new();
    for folder in roots
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .filter(|folder| folder.is_dir())
    {
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders
        .iter()
        .map(|folder| folder.to_string_lossy().into_owned())
        .collect()
}

fn catalog_view(
    catalog: &provider_session_machines::ProviderSettingsCatalog,
    current_mode: Option<String>,
    provider: Option<collaboration_protocol::ProviderKind>,
) -> ProviderSettingsCatalogView {
    ProviderSettingsCatalogView {
        current_mode,
        modes: catalog
            .modes
            .iter()
            .map(|choice| choice_view(choice, provider))
            .collect(),
        config_options: catalog
            .config_options
            .iter()
            .map(|option| ProviderConfigOptionView {
                id: option.id.clone(),
                name: option.name.clone(),
                category: option
                    .category
                    .map(crate::provider_operation_settlement::provider_setting_name),
                current_value: match &option.current_value {
                    provider_session_machines::ProviderConfigValue::Select(value) => {
                        ProviderConfigValueView::Select {
                            value: value.clone(),
                        }
                    }
                    provider_session_machines::ProviderConfigValue::Boolean(value) => {
                        ProviderConfigValueView::Boolean { value: *value }
                    }
                },
                choices: option
                    .choices
                    .iter()
                    .map(|choice| {
                        choice_view(
                            choice,
                            provider.filter(|_| {
                                option.category
                                    == Some(provider_session_machines::ProviderSettingKind::Mode)
                            }),
                        )
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn choice_view(
    choice: &provider_session_machines::ProviderSettingChoice,
    provider: Option<collaboration_protocol::ProviderKind>,
) -> ProviderSettingChoiceView {
    ProviderSettingChoiceView {
        value: choice.value.clone(),
        requires_full_access_approval: provider
            .is_some_and(|p| collaboration_contracts::is_full_access_mode(p, &choice.value)),
        label: choice.label.clone(),
    }
}

fn state_tag(state: SessionState, waiting: bool) -> ProviderSessionState {
    match state {
        SessionState::Idle | SessionState::Running if waiting => {
            ProviderSessionState::RequiresAction
        }
        SessionState::Unloaded => ProviderSessionState::Unloaded,
        SessionState::Idle => ProviderSessionState::Idle,
        SessionState::Running => ProviderSessionState::Running,
        SessionState::RequiresAction { .. } => ProviderSessionState::RequiresAction,
        SessionState::AuthenticationRequired => ProviderSessionState::AuthenticationRequired,
        SessionState::Closed => ProviderSessionState::Closed,
        SessionState::Archived => ProviderSessionState::Archived,
    }
}

fn failure(kind: ProviderInspectFailureKind, target: &SessionRef) -> ProviderInspectFailure {
    ProviderInspectFailure {
        kind,
        stage: None,
        target: Some(target.clone()),
        message: match kind {
            ProviderInspectFailureKind::NotFound => "provider Session is unknown".into(),
            ProviderInspectFailureKind::Unavailable => {
                "provider Session inspection is unavailable".into()
            }
            ProviderInspectFailureKind::Overloaded => {
                "provider Session inspection is overloaded".into()
            }
        },
    }
}

impl ExternalProviderSupervisor {
    pub async fn session_model_catalog(
        &self,
        target: &SessionRef,
    ) -> Result<
        Vec<collaboration_contracts::ProviderModelEntry>,
        collaboration_contracts::SessionModelCatalogError,
    > {
        use collaboration_contracts::SessionModelCatalogError;
        if self
            .inner
            .store
            .lock()
            .await
            .session_record(target)
            .await
            .map_err(|_| SessionModelCatalogError::Unavailable)?
            .is_none()
        {
            return Err(SessionModelCatalogError::SessionNotFound);
        }
        let catalog = match self.owner_session_catalog(target).await {
            Some(catalog) => catalog,
            None => self
                .inner
                .settings_catalogs
                .lock()
                .await
                .get(target)
                .cloned()
                .ok_or(SessionModelCatalogError::Unavailable)?,
        };
        Ok(crate::provider_model_catalog::model_entries(&catalog))
    }
}

#[cfg(test)]
#[path = "provider_session_inspection_test.rs"]
mod tests;

#[cfg(test)]
#[path = "inspection_approval_test.rs"]
mod approval_tests;
