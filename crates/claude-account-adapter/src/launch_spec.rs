//! Pure-data launch specification and the launch-environment policy it implies.
use crate::{ClaudeAdapterError as Error, ClaudeProfileHome};
use std::{fmt, path::PathBuf};
use switchboard_account_contracts::{AccountProfileId, DoorEpoch, LaunchMode, LeaseId};
use zeroize::Zeroizing;

pub const CLAUDE_CONFIG_DIR_ENV: &str = "CLAUDE_CONFIG_DIR";
pub const CLAUDE_CODE_OAUTH_TOKEN_ENV: &str = "CLAUDE_CODE_OAUTH_TOKEN";
pub const ANTHROPIC_BASE_URL_ENV: &str = "ANTHROPIC_BASE_URL";
pub const ANTHROPIC_AUTH_TOKEN_ENV: &str = "ANTHROPIC_AUTH_TOKEN";
pub const ANTHROPIC_API_KEY_ENV: &str = "ANTHROPIC_API_KEY";

/// Removed from every configured and ambient source before the profile's own values apply.
/// This drops the legacy loopback proxy pair and any other profile's credentials.
pub const STRIPPED_LAUNCH_ENV: [&str; 5] = [
    ANTHROPIC_BASE_URL_ENV,
    ANTHROPIC_AUTH_TOKEN_ENV,
    ANTHROPIC_API_KEY_ENV,
    CLAUDE_CODE_OAUTH_TOKEN_ENV,
    CLAUDE_CONFIG_DIR_ENV,
];

/// The only ambient variables a Claude child inherits from the Host process.
pub const LAUNCH_ENV_ALLOWLIST: [&str; 7] = [
    "PATH",
    "HOME",
    "LANG",
    "LC_ALL",
    "TERM",
    "TMPDIR",
    "CLAUDE_CODE_EXECUTABLE",
];

/// Keep only allowlisted ambient variables. The Host supplies its environment.
pub fn filter_launch_allowlist(
    ambient: impl IntoIterator<Item = (String, String)>,
) -> Vec<(String, String)> {
    ambient
        .into_iter()
        .filter(|(name, _)| LAUNCH_ENV_ALLOWLIST.contains(&name.as_str()))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommercialDeliveryKind {
    GatewayBearer,
    ShortLivedCloudSts,
    DirectApiKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeCredentialSource {
    /// `claude auth login` state inside the isolated directory.
    PersonalLogin,
    /// A sealed `claude setup-token` delivered as `CLAUDE_CODE_OAUTH_TOKEN`.
    PersonalSetupToken,
    /// A commercial vault lease, held only in memory.
    CommercialLease {
        lease_id: LeaseId,
        expires_at_ms: i64,
        delivery: CommercialDeliveryKind,
    },
}

/// What a Claude child needs. Deliberately not `Serialize`; `Debug` names variables only.
#[derive(Clone, PartialEq, Eq)]
pub struct ClaudeLaunchSpec {
    pub profile_id: AccountProfileId,
    pub epoch: DoorEpoch,
    pub mode: LaunchMode,
    pub config_dir: PathBuf,
    pub env_overrides: Vec<(String, Zeroizing<String>)>,
    pub strip_env_vars: Vec<&'static str>,
    pub read_only_skill_roots: Vec<PathBuf>,
    pub credential_source: ClaudeCredentialSource,
}

impl fmt::Debug for ClaudeLaunchSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let overrides: Vec<_> = self
            .env_overrides
            .iter()
            .map(|(name, _)| format!("{name}=[redacted]"))
            .collect();
        f.debug_struct("ClaudeLaunchSpec")
            .field("profile_id", &self.profile_id)
            .field("epoch", &self.epoch)
            .field("mode", &self.mode)
            .field("config_dir", &self.config_dir)
            .field("env_overrides", &overrides)
            .field("strip_env_vars", &self.strip_env_vars)
            .field("read_only_skill_roots", &self.read_only_skill_roots)
            .field("credential_source", &self.credential_source)
            .finish()
    }
}

/// `--bare` skips Claude's own authentication and settings discovery. It is never passed.
pub fn assert_no_bare_flag(arguments: &[String]) -> Result<(), Error> {
    if arguments.iter().any(|argument| {
        argument == "--bare" || argument == "-bare" || argument.starts_with("--bare=")
    }) {
        return Err(Error::BareFlagForbidden);
    }
    Ok(())
}

pub(crate) fn validate_variable_name(name: &str) -> Result<(), Error> {
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    if !valid {
        return Err(Error::InvalidLeaseVariable);
    }
    Ok(())
}

/// The one check every credential variable passes before any Claude child sees it,
/// whether it launches the worker or only probes sign-in: a valid name, never the
/// isolated directory, never a variable the Host controls, never twice.
pub(crate) fn validate_lease_env_entries(
    extra_env: &[(String, Zeroizing<String>)],
) -> Result<(), Error> {
    for (index, (name, _)) in extra_env.iter().enumerate() {
        validate_variable_name(name)?;
        if name == CLAUDE_CONFIG_DIR_ENV
            || LAUNCH_ENV_ALLOWLIST.contains(&name.as_str())
            || extra_env
                .iter()
                .take(index)
                .any(|(earlier, _)| earlier == name)
        {
            return Err(Error::InvalidLeaseVariable);
        }
    }
    Ok(())
}

fn set(environment: &mut Vec<(String, String)>, name: &str, value: &str) {
    environment.retain(|(existing, _)| existing != name);
    environment.push((name.to_owned(), value.to_owned()));
}

/// Build the specification. The isolated directory is pinned last, so no credential
/// source can redirect it.
pub(crate) fn build_launch_spec(
    home: &ClaudeProfileHome,
    epoch: DoorEpoch,
    mode: LaunchMode,
    credential_source: ClaudeCredentialSource,
    credentials: Vec<(String, Zeroizing<String>)>,
) -> Result<ClaudeLaunchSpec, Error> {
    // A lease that moved `HOME`, `PATH` or `CLAUDE_CODE_EXECUTABLE` could redirect
    // the profile home or swap the executable.
    validate_lease_env_entries(&credentials)?;
    let mut env_overrides = credentials;
    let config_dir = home
        .config_dir
        .to_str()
        .ok_or(Error::InvalidProfileDirectory {
            reason: "configuration directory is not UTF-8",
        })?;
    env_overrides.push((
        CLAUDE_CONFIG_DIR_ENV.to_owned(),
        Zeroizing::new(config_dir.to_owned()),
    ));
    Ok(ClaudeLaunchSpec {
        profile_id: home.profile_id,
        epoch,
        mode,
        config_dir: home.config_dir.clone(),
        env_overrides,
        strip_env_vars: STRIPPED_LAUNCH_ENV.to_vec(),
        read_only_skill_roots: home.skill_roots.clone(),
        credential_source,
    })
}

impl ClaudeLaunchSpec {
    pub(crate) fn check_lease(&self, now_ms: i64) -> Result<(), Error> {
        if let ClaudeCredentialSource::CommercialLease { expires_at_ms, .. } =
            self.credential_source
            && now_ms >= expires_at_ms
        {
            return Err(Error::CommercialLeaseExpired);
        }
        Ok(())
    }
    pub fn override_value(&self, name: &str) -> Option<&str> {
        self.env_overrides
            .iter()
            .find(|(existing, _)| existing == name)
            .map(|(_, value)| value.as_str())
    }

    fn check_invariants(&self) -> Result<(), Error> {
        let config_dirs: Vec<_> = self
            .env_overrides
            .iter()
            .filter(|(name, _)| name == CLAUDE_CONFIG_DIR_ENV)
            .collect();
        let pinned = matches!(config_dirs.as_slice(), [(_, value)]
            if std::path::Path::new(value.as_str()) == self.config_dir);
        let strips_all = STRIPPED_LAUNCH_ENV
            .iter()
            .all(|name| self.strip_env_vars.contains(name));
        if !pinned || !strips_all {
            return Err(Error::InvalidProfileDirectory {
                reason: "launch specification lost its isolated directory or strip list",
            });
        }
        Ok(())
    }

    /// The complete child environment for a cleared, allowlisted launch:
    /// allowlisted ambient values, then configured values, then this profile's own
    /// values. Stripped names never survive from the first two sources.
    pub fn launch_environment(
        &self,
        arguments: &[String],
        configured: &[(String, String)],
        ambient: &[(String, String)],
    ) -> Result<Vec<(String, String)>, Error> {
        assert_no_bare_flag(arguments)?;
        self.check_invariants()?;
        let stripped = |name: &str| self.strip_env_vars.contains(&name);
        let mut environment = Vec::new();
        for (name, value) in ambient {
            if LAUNCH_ENV_ALLOWLIST.contains(&name.as_str()) && !stripped(name) {
                set(&mut environment, name, value);
            }
        }
        for (name, value) in configured {
            if !stripped(name) {
                set(&mut environment, name, value);
            }
        }
        for (name, value) in &self.env_overrides {
            set(&mut environment, name, value);
        }
        Ok(environment)
    }

    /// The supervisor consumes the environment, so a restore must carry this exact home.
    pub(crate) fn matches_home(&self, home: &ClaudeProfileHome) -> bool {
        self.profile_id == home.profile_id
            && self.config_dir == home.config_dir
            && self.read_only_skill_roots == home.skill_roots
            && self.check_invariants().is_ok()
    }
}

#[cfg(test)]
#[path = "launch_spec_test.rs"]
mod tests;
