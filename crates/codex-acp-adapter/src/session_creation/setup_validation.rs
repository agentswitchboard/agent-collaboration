//! Validate the admission-specific actors, fresh-thread settings and private scratch scope.
use super::{RouterAccess, SessionSetupError, Value};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreateActorPolicy {
    LocalSessions,
    AdmittedRemoteGrant,
}

pub(crate) fn validate_create_actors(
    params: &Value,
    local_service: Option<&collaboration_protocol::UuidIdentity>,
    policy: CreateActorPolicy,
) -> Result<(), SessionSetupError> {
    use collaboration_protocol::ProviderIdentity;
    for field in ["createdBy", "approver"] {
        let raw = params
            .pointer("/_meta/codexRouter")
            .and_then(|metadata| metadata.get(field))
            .cloned()
            .ok_or(SessionSetupError::InvalidParameters)?;
        match policy {
            CreateActorPolicy::LocalSessions => {
                let actor: collaboration_protocol::SessionRef = serde_json::from_value(raw)
                    .map_err(|_| SessionSetupError::InvalidParameters)?;
                if local_service.is_some_and(|service| actor.endpoint.service_id != *service) {
                    return Err(SessionSetupError::ConfigurationMismatch);
                }
            }
            CreateActorPolicy::AdmittedRemoteGrant => {
                let Ok(ProviderIdentity::Human { human_id }) = serde_json::from_value(raw) else {
                    return Err(SessionSetupError::InvalidParameters);
                };
                if !matches!(human_id.as_str().split_once(':'),Some(("central-person" | "central-parent" | "central-session", id)) if !id.is_empty())
                {
                    return Err(SessionSetupError::InvalidParameters);
                }
            }
        }
    }
    Ok(())
}
pub(super) struct RouterModelChoice<'a> {
    /// Absent only on fork, where the source thread's value is inherited.
    pub(super) model: Option<&'a str>,
    pub(super) effort: Option<&'a str>,
    pub(super) fork_thread_id: Option<&'a str>,
    pub(super) access: RouterAccess,
    pub(super) scratch_path: &'a str,
    /// The permission mode the caller asked for: only `auto` (or none) for Codex.
    pub(super) requested_mode: Option<&'a str>,
}

pub(super) fn router_model_choice(
    params: &Value,
    policy: CreateActorPolicy,
) -> Result<RouterModelChoice<'_>, SessionSetupError> {
    let router = params
        .pointer("/_meta/codexRouter")
        .and_then(Value::as_object)
        .ok_or(SessionSetupError::InvalidParameters)?;
    let choice_value = |key: &str| -> Result<Option<&str>, SessionSetupError> {
        match router.get(key) {
            None => Ok(None),
            Some(value) => Ok(Some(
                value
                    .as_str()
                    .filter(|value| {
                        !value.trim().is_empty() && !value.chars().any(char::is_whitespace)
                    })
                    .ok_or(SessionSetupError::InvalidParameters)?,
            )),
        }
    };
    let model = choice_value("model")?;
    let effort = choice_value("effort")?;
    let fork_thread_id = router
        .get("forkThreadId")
        .map(|value| {
            value
                .as_str()
                .filter(|value| !value.is_empty())
                .ok_or(SessionSetupError::InvalidParameters)
        })
        .transpose()?;
    let access = match router
        .get("access")
        .and_then(Value::as_str)
        .ok_or(SessionSetupError::InvalidParameters)?
    {
        "write-restricted" => RouterAccess::WriteRestricted,
        "workspace-write" => RouterAccess::WorkspaceWrite,
        _ => return Err(SessionSetupError::InvalidParameters),
    };
    validate_create_actors(params, None, policy)?;
    let scratch_path = router
        .get("scratchPath")
        .and_then(Value::as_str)
        .ok_or(SessionSetupError::InvalidParameters)?;
    let scratch_scope = router
        .get("scratchScope")
        .and_then(Value::as_str)
        .ok_or(SessionSetupError::InvalidParameters)?;
    let root_message_id = router.get("rootMessageId").and_then(Value::as_str);
    let requested_mode = match router.get("mode") {
        None | Some(Value::Null) => None,
        Some(Value::String(mode)) if mode == "auto" => Some(mode.as_str()),
        Some(_) => return Err(SessionSetupError::InvalidParameters),
    };
    // A fresh thread must state both choices; only a fork may inherit them.
    if fork_thread_id.is_none() && (model.is_none() || effort.is_none()) {
        return Err(SessionSetupError::InvalidParameters);
    }
    validate_scratch(scratch_path, scratch_scope, root_message_id)?;
    Ok(RouterModelChoice {
        model,
        effort,
        fork_thread_id,
        access,
        scratch_path,
        requested_mode,
    })
}
fn validate_scratch(
    scratch_path: &str,
    scratch_scope: &str,
    root_message_id: Option<&str>,
) -> Result<(), SessionSetupError> {
    let scope_valid = if let Some(root) = root_message_id {
        collaboration_protocol::UuidIdentity::try_from(root.to_owned()).is_ok()
            && scratch_scope == root
    } else {
        scratch_scope
            .strip_prefix("session-")
            .is_some_and(|id| collaboration_protocol::UuidIdentity::try_from(id.to_owned()).is_ok())
    };
    let path = Path::new(scratch_path);
    if !scope_valid
        || !path.is_absolute()
        || path.file_name().and_then(|name| name.to_str()) != Some(scratch_scope)
        || path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            != Some("scratch")
    {
        return Err(SessionSetupError::InvalidParameters);
    }
    let metadata =
        std::fs::symlink_metadata(path).map_err(|_| SessionSetupError::InvalidParameters)?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(SessionSetupError::InvalidParameters);
    }
    Ok(())
}
pub(super) async fn normalized_directory(value: &str) -> Result<PathBuf, SessionSetupError> {
    let path = Path::new(value);
    if !path.is_absolute() || value.contains('\0') {
        return Err(SessionSetupError::InvalidParameters);
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    #[cfg(feature = "test-support")]
    crate::test_support::binding_preservation::hold_at(
        crate::test_support::binding_preservation::PreservationPhase::DuringDirectoryNormalization,
    )
    .await;
    tokio::task::spawn_blocking(move || match std::fs::canonicalize(&normalized) {
        Ok(canonical) => Ok(canonical),
        // Native setup will reject an absent cwd. Keep lexical normalization
        // here so a native rejection retains its existing error category.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(normalized),
        Err(_) => Err(SessionSetupError::InvalidParameters),
    })
    .await
    .map_err(|_| SessionSetupError::Unavailable)?
}

#[cfg(test)]
#[path = "setup_validation_test.rs"]
mod tests;
