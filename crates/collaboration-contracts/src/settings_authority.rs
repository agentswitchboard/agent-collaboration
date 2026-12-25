//! Running-session settings authority policy (D76), the full-access mode
//! guard, and when the Mac owner's `session_full_access` approval (D119, P1)
//! stands in for the Owner.
//!
//! Pure domain rules shared between MCP transport adapters, service dispatch,
//! and Host provider supervisors. The Host only carries out a decision made
//! here: it uses an approval at Central when told to, and nothing else.

use collaboration_protocol::{
    ProviderIdentity, ProviderKind, ProviderSettingName, ProviderSettingsFailure,
    ProviderSettingsFailureKind, SessionRef,
};
use message_board::HumanId;

/// Why a start in full-access mode without the Mac owner's approval is
/// refused before anything reaches the agent.
pub const FULL_ACCESS_REFUSAL: &str = "full access needs the Mac owner's approval: run `codex-router session request-full-access`, have the owner approve it in Switchboard, then pass its approval id";

/// Why a non-Owner (Parent or Delegate) mode change into full access without
/// an approval is refused (D76, D119).
pub const OWNER_ONLY_FULL_ACCESS_REFUSAL: &str = "full access needs the Owner or the Mac owner's approval; without one, Parent and Delegate sessions may only change safe settings";

/// Whether a running-session settings call presents the Mac owner's
/// `session_full_access` approval id.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FullAccessApproval {
    NotPresented,
    Presented,
}

/// What the caller may do with an authorized running-session setting.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsDecision {
    /// Apply the setting now.
    Apply(SettingsAuthorityRole),
    /// A full-access mode under the Mac owner's approval: use the approval
    /// once at Central for exactly this session, mode and workspace first,
    /// and apply only if Central confirms it was used.
    ApplyAfterApprovalUsed(SettingsAuthorityRole),
}

impl SettingsDecision {
    #[must_use]
    pub const fn role(self) -> SettingsAuthorityRole {
        match self {
            Self::Apply(role) | Self::ApplyAfterApprovalUsed(role) => role,
        }
    }
}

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModeAuthority {
    Safe,
    ApprovalPossible,
    OwnerSocketOnly,
}

#[derive(Clone, Copy)]
pub enum ModePolicy<'a> {
    BuiltIn(ProviderKind),
    Custom(&'a std::collections::BTreeSet<String>),
    Unknown,
}

impl ModePolicy<'_> {
    #[must_use]
    pub fn classify(self, mode: &str) -> ModeAuthority {
        match self {
            Self::BuiltIn(kind) if is_full_access_mode(kind, mode) => {
                ModeAuthority::ApprovalPossible
            }
            Self::BuiltIn(_) => ModeAuthority::Safe,
            Self::Custom(safe) if mode == "auto" || safe.contains(mode) => ModeAuthority::Safe,
            Self::Custom(_) | Self::Unknown => ModeAuthority::OwnerSocketOnly,
        }
    }
}

pub const UNAVAILABLE_AGENT: &str = "this agent is not available on this Mac";

#[must_use]
pub fn unlisted_mode_refusal(mode: &str) -> String {
    format!(
        "mode {mode:?} is not in this agent's safeModes. Add it to safeModes in settings.jsonc or set it from the owner's socket after starting the session"
    )
}

/// Whether `mode` is the provider's mode that switches every check off.
///
/// Claude advertises `bypassPermissions`. Cursor's ACP modes (`agent`, `plan`, `ask`)
/// include none: its run-everything is a CLI flag, not a mode a Router session can name.
/// Antigravity's ACP modes (`default`, `accept-edits`, `auto`, `plan`) include none either:
/// its `--dangerously-skip-permissions` is a launch flag the Router never passes.
#[must_use]
pub fn is_full_access_mode(provider: ProviderKind, mode: &str) -> bool {
    full_access_mode(provider) == Some(mode)
}

/// The one mode of `provider` that switches every check off, if it offers one:
/// what a `session_full_access` approval for that agent names.
#[must_use]
pub const fn full_access_mode(provider: ProviderKind) -> Option<&'static str> {
    match provider {
        ProviderKind::ClaudeCode => Some("bypassPermissions"),
        ProviderKind::Cursor | ProviderKind::Antigravity => None,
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
/// - A request to enter a provider full-access mode (`bypassPermissions`) that
///   presents the Mac owner's approval is decided `ApplyAfterApprovalUsed`
///   for any authorized actor: the approval, not the caller's tier, carries
///   the owner's say, so the caller must use it at Central first (D119, P1).
///   The actor is authorized before that, so a caller who may not change the
///   session never spends the owner's approval.
/// - Any non-Owner request to enter a full-access mode without an approval is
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
    policy: ModePolicy<'_>,
    target: &SessionRef,
    created_by: &ProviderIdentity,
    approver: &ProviderIdentity,
    actor: &ProviderIdentity,
    setting: Option<(ProviderSettingName, &str)>,
    approval: FullAccessApproval,
) -> Result<SettingsDecision, ProviderSettingsFailure> {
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

    let Some((ProviderSettingName::Mode, value)) = setting else {
        return Ok(SettingsDecision::Apply(role));
    };
    if matches!(policy, ModePolicy::Unknown) {
        return Err(ProviderSettingsFailure {
            kind: ProviderSettingsFailureKind::Unavailable,
            stage: None,
            target: Some(target.clone()),
            message: crate::missing_custom_agent_message(&target.endpoint)
                .unwrap_or(UNAVAILABLE_AGENT)
                .to_owned(),
            setting: Some(ProviderSettingName::Mode),
            value: Some(value.to_owned()),
            advertised: Vec::new(),
        });
    }
    match policy.classify(value) {
        ModeAuthority::Safe => return Ok(SettingsDecision::Apply(role)),
        ModeAuthority::OwnerSocketOnly if role == SettingsAuthorityRole::Owner => {
            return Ok(SettingsDecision::Apply(role));
        }
        ModeAuthority::OwnerSocketOnly => {
            return Err(wrong_actor_failure(
                target,
                &unlisted_mode_refusal(value),
                Some(ProviderSettingName::Mode),
                Some(value.to_owned()),
            ));
        }
        ModeAuthority::ApprovalPossible => {}
    }
    match (approval, role) {
        (FullAccessApproval::Presented, _) => Ok(SettingsDecision::ApplyAfterApprovalUsed(role)),
        (FullAccessApproval::NotPresented, SettingsAuthorityRole::Owner) => {
            Ok(SettingsDecision::Apply(role))
        }
        (FullAccessApproval::NotPresented, SettingsAuthorityRole::ParentOrDelegate) => {
            Err(wrong_actor_failure(
                target,
                OWNER_ONLY_FULL_ACCESS_REFUSAL,
                Some(ProviderSettingName::Mode),
                Some(value.to_owned()),
            ))
        }
    }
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
