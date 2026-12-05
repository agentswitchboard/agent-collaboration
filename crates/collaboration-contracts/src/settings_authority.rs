//! Running-session settings authority policy (D76) and full-access mode guard.
//!
//! Pure domain rules shared between MCP transport adapters, service dispatch,
//! and Host provider supervisors.

use collaboration_protocol::{
    ProviderIdentity, ProviderKind, ProviderSettingName, ProviderSettingsFailure,
    ProviderSettingsFailureKind, SessionRef,
};
use message_board::HumanId;

/// Why an unauthenticated start in full-access mode is refused before anything reaches the agent.
pub const FULL_ACCESS_REFUSAL: &str = "full access is refused until the Router can prove the request comes from you (session authentication, Feature 2)";

/// Why a non-Owner (Parent or Delegate) mode change into full access is refused (D76).
pub const OWNER_ONLY_FULL_ACCESS_REFUSAL: &str =
    "full access is Owner-only; Parent and Delegate sessions may only change safe settings";

/// Transport-level caller authentication backing a running-session settings call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsTransportAuthority {
    /// Request arrived over the OS-protected (`0600`) local Owner Unix socket
    /// or another Host-trusted local owner interface.
    OwnerSocket,
    /// Request arrived over an unauthenticated model-facing TCP listener or
    /// any caller without Owner transport authentication.
    ModelTcp,
}

/// Running-session settings authority tier under D76.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsAuthorityRole {
    /// Verified Host Owner over `OwnerSocket`: authorized for every setting including
    /// full-access modes such as Claude `bypassPermissions`.
    Owner,
    /// Parent session (creator/approver) or Delegate (target session itself):
    /// authorized for `model`, `effort`, `fast`, and safe modes; refused on full-access modes.
    ParentOrDelegate,
}

/// Whether `mode` is the provider's mode that switches every check off.
///
/// Claude advertises `bypassPermissions`. Cursor's ACP modes (`agent`, `plan`, `ask`)
/// include none: its run-everything is a CLI flag, not a mode a Router session can name.
/// Antigravity's ACP modes (`default`, `accept-edits`, `auto`, `plan`) include none either:
/// its `--dangerously-skip-permissions` is a launch flag the Router never passes.
#[must_use]
pub fn is_full_access_mode(provider: ProviderKind, mode: &str) -> bool {
    match provider {
        ProviderKind::ClaudeCode => mode == "bypassPermissions",
        ProviderKind::Cursor | ProviderKind::Antigravity => false,
    }
}

/// Evaluates D76 running-session settings authority before any provider RPC is dispatched.
///
/// - `ProviderIdentity::Human { human_id }` is authorized ONLY as `Owner`, and ONLY when the
///   request arrived over `SettingsTransportAuthority::OwnerSocket` AND `human_id` matches the
///   Host's configured `configured_owner`. Unauthenticated `ModelTcp` callers and distinct
///   humans (even if named in `created_by` or `approver`) are refused with `WrongActor`.
/// - `ProviderIdentity::Session(caller)` is authorized as `ParentOrDelegate` when `actor` is
///   `created_by`, `approver`, or the `target` session itself.
/// - Any non-Owner request to enter a provider full-access mode (`bypassPermissions`) is
///   refused with `WrongActor` before anything reaches the agent.
#[expect(
    clippy::too_many_arguments,
    reason = "Explicit pure inputs make the D76 authorization boundary self-contained and testable."
)]
#[expect(
    clippy::result_large_err,
    reason = "The typed failure retains the full published operation payload."
)]
pub fn authorize_running_session_setting(
    transport: SettingsTransportAuthority,
    configured_owner: Option<&HumanId>,
    provider: Option<ProviderKind>,
    target: &SessionRef,
    created_by: &ProviderIdentity,
    approver: &ProviderIdentity,
    actor: &ProviderIdentity,
    setting: Option<(ProviderSettingName, &str)>,
) -> Result<SettingsAuthorityRole, ProviderSettingsFailure> {
    let role = match actor {
        ProviderIdentity::Human { human_id } => {
            if transport == SettingsTransportAuthority::OwnerSocket
                && configured_owner == Some(human_id)
            {
                SettingsAuthorityRole::Owner
            } else {
                return Err(wrong_actor_failure(
                    target,
                    if transport != SettingsTransportAuthority::OwnerSocket {
                        "Owner settings actions require the authenticated local Owner socket"
                    } else {
                        "only the configured Host Owner, Parent, or Delegate Session may change Session settings"
                    },
                    None,
                    None,
                ));
            }
        }
        ProviderIdentity::Session(caller) => {
            if actor == created_by || actor == approver || caller == target {
                SettingsAuthorityRole::ParentOrDelegate
            } else {
                return Err(wrong_actor_failure(
                    target,
                    "only the configured Host Owner, Parent, or Delegate Session may change Session settings",
                    None,
                    None,
                ));
            }
        }
    };

    if let Some((ProviderSettingName::Mode, value)) = setting
        && role != SettingsAuthorityRole::Owner
        && provider.is_some_and(|kind| is_full_access_mode(kind, value))
    {
        return Err(wrong_actor_failure(
            target,
            OWNER_ONLY_FULL_ACCESS_REFUSAL,
            Some(ProviderSettingName::Mode),
            Some(value.to_owned()),
        ));
    }

    Ok(role)
}

fn wrong_actor_failure(
    target: &SessionRef,
    message: &str,
    setting: Option<ProviderSettingName>,
    value: Option<String>,
) -> ProviderSettingsFailure {
    ProviderSettingsFailure {
        kind: ProviderSettingsFailureKind::WrongActor,
        stage: None,
        target: Some(target.clone()),
        message: message.to_owned(),
        setting,
        value,
        advertised: Vec::new(),
    }
}

#[cfg(test)]
#[path = "settings_authority_test.rs"]
mod tests;
