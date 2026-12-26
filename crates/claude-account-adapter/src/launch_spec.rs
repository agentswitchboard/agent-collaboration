//! Shared environment policy for Claude workers and isolated CLI probes.
use crate::{ClaudeAdapterError as Error, ClaudeProfileHome};
use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
};
use switchboard_account_contracts::{AccountProfileId, DoorEpoch, HarnessAuthMethod, LaunchMode};
use switchboard_credential_custody::HarnessToken;
use zeroize::Zeroizing;

pub const CLAUDE_CONFIG_DIR_ENV: &str = "CLAUDE_CONFIG_DIR";
pub const CLAUDE_CODE_OAUTH_TOKEN_ENV: &str = "CLAUDE_CODE_OAUTH_TOKEN";
pub const ANTHROPIC_BASE_URL_ENV: &str = "ANTHROPIC_BASE_URL";
pub const ANTHROPIC_AUTH_TOKEN_ENV: &str = "ANTHROPIC_AUTH_TOKEN";
pub const ANTHROPIC_API_KEY_ENV: &str = "ANTHROPIC_API_KEY";

pub const CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST_ENV: &str = "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST";

pub const STRIPPED_LAUNCH_ENV: [&str; 12] = [
    ANTHROPIC_BASE_URL_ENV,
    ANTHROPIC_API_KEY_ENV,
    ANTHROPIC_AUTH_TOKEN_ENV,
    "ANTHROPIC_CUSTOM_HEADERS",
    CLAUDE_CODE_OAUTH_TOKEN_ENV,
    CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST_ENV,
    "AWS_BEARER_TOKEN_BEDROCK",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CODEX_ROUTER_TOKEN",
    CLAUDE_CONFIG_DIR_ENV,
];

/// Only stored login lets Claude choose credentials from its isolated directory.
#[derive(Debug)]
pub enum ClaudeLaunchAuth {
    OAuth,
    SetupToken(HarnessToken),
    ApiKey(HarnessToken),
}

impl ClaudeLaunchAuth {
    fn method(&self) -> HarnessAuthMethod {
        match self {
            Self::OAuth => HarnessAuthMethod::OAuth,
            Self::SetupToken(_) => HarnessAuthMethod::SetupToken,
            Self::ApiKey(_) => HarnessAuthMethod::ApiKey,
        }
    }

    pub(crate) fn profile_environment(
        &self,
        config_dir: &Path,
    ) -> Result<Vec<(String, Zeroizing<String>)>, Error> {
        let config_dir = config_dir.to_str().ok_or(Error::InvalidProfileDirectory {
            reason: "configuration directory is not UTF-8",
        })?;
        let mut env = vec![(
            CLAUDE_CONFIG_DIR_ENV.to_owned(),
            Zeroizing::new(config_dir.to_owned()),
        )];
        let (name, secret) = match self {
            Self::OAuth => return Ok(env),
            Self::SetupToken(token) => (CLAUDE_CODE_OAUTH_TOKEN_ENV, token),
            Self::ApiKey(key) => (ANTHROPIC_API_KEY_ENV, key),
        };
        env.push((
            CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST_ENV.to_owned(),
            Zeroizing::new("1".to_owned()),
        ));
        env.push((
            name.to_owned(),
            Zeroizing::new(secret.expose_secret().to_owned()),
        ));
        Ok(env)
    }
}

/// Merge the supplied sources before applying profile values. Never read process
/// state here, so a worker and its probes use the same injected environment.
pub(crate) fn base_environment(
    ambient: &[(String, String)],
    configured: &[(String, String)],
) -> BTreeMap<String, String> {
    let mut env: BTreeMap<_, _> = ambient
        .iter()
        .chain(configured)
        .filter(|(name, _)| !STRIPPED_LAUNCH_ENV.contains(&name.as_str()))
        .cloned()
        .collect();
    // Configured overrides must not move the user home or plugin seed.
    if let Some((_, home)) = ambient.iter().rev().find(|(name, _)| name == "HOME") {
        env.insert("HOME".to_owned(), home.clone());
    }
    if let Some(home) = env.get("HOME") {
        let seed = Path::new(home).join(".claude/plugins");
        env.insert(
            "CLAUDE_CODE_PLUGIN_SEED_DIR".to_owned(),
            seed.to_string_lossy().into_owned(),
        );
    }
    env.insert("CLAUDE_CODE_SYNC_PLUGIN_INSTALL".to_owned(), "1".to_owned());
    env
}

/// The environment of a Claude program in an empty folder without an account, started only
/// to learn what it can do. It sees neither the user's home nor any credential.
pub fn signed_out_environment(
    folder: &Path,
    configured: &[(String, String)],
    ambient: &[(String, String)],
) -> Result<Vec<(String, String)>, Error> {
    let folder = folder.to_str().ok_or(Error::InvalidProfileDirectory {
        reason: "folder is not UTF-8",
    })?;
    let mut environment: BTreeMap<_, _> = ambient
        .iter()
        .filter(|(name, _)| SIGNED_OUT_AMBIENT.contains(&name.as_str()))
        .chain(configured)
        .filter(|(name, _)| !STRIPPED_LAUNCH_ENV.contains(&name.as_str()))
        .cloned()
        .collect();
    for name in ["HOME", CLAUDE_CONFIG_DIR_ENV] {
        environment.insert(name.to_owned(), folder.to_owned());
    }
    Ok(environment.into_iter().collect())
}

/// What a program needs from the Host to run at all.
const SIGNED_OUT_AMBIENT: [&str; 5] = ["PATH", "LANG", "LC_ALL", "TMPDIR", "USER"];

/// What a Claude child needs. Deliberately not `Serialize`; `Debug` names variables only.
#[derive(Clone, PartialEq, Eq)]
pub struct ClaudeLaunchSpec {
    pub profile_id: AccountProfileId,
    pub epoch: DoorEpoch,
    pub mode: LaunchMode,
    pub config_dir: PathBuf,
    pub(crate) env_overrides: Vec<(String, Zeroizing<String>)>,
    pub(crate) strip_env_vars: Vec<&'static str>,
    pub read_only_skill_roots: Vec<PathBuf>,
    pub auth_method: HarnessAuthMethod,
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
            .field("auth_method", &self.auth_method)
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

pub(crate) fn build_launch_spec(
    home: &ClaudeProfileHome,
    epoch: DoorEpoch,
    mode: LaunchMode,
    auth: ClaudeLaunchAuth,
) -> Result<ClaudeLaunchSpec, Error> {
    Ok(ClaudeLaunchSpec {
        profile_id: home.profile_id,
        epoch,
        mode,
        config_dir: home.config_dir.clone(),
        env_overrides: auth.profile_environment(&home.config_dir)?,
        strip_env_vars: STRIPPED_LAUNCH_ENV.to_vec(),
        read_only_skill_roots: home.skill_roots.clone(),
        auth_method: auth.method(),
    })
}

impl ClaudeLaunchSpec {
    pub fn override_value(&self, name: &str) -> Option<&str> {
        self.env_overrides
            .iter()
            .find(|(existing, _)| existing == name)
            .map(|(_, value)| value.as_str())
    }

    fn check_invariants(&self) -> Result<(), Error> {
        let Some(((name, value), auth)) = self.env_overrides.split_first() else {
            return Err(Error::InvalidProfileDirectory {
                reason: "launch specification lost its isolated directory",
            });
        };
        if name != CLAUDE_CONFIG_DIR_ENV
            || Path::new(value.as_str()) != self.config_dir
            || self.strip_env_vars != STRIPPED_LAUNCH_ENV
        {
            return Err(Error::InvalidProfileDirectory {
                reason: "launch specification lost its isolated directory or strip list",
            });
        }
        let expected_name = match self.auth_method {
            HarnessAuthMethod::OAuth if auth.is_empty() => return Ok(()),
            HarnessAuthMethod::OAuth => return Err(Error::AuthMethodMismatch),
            HarnessAuthMethod::SetupToken => CLAUDE_CODE_OAUTH_TOKEN_ENV,
            HarnessAuthMethod::ApiKey => ANTHROPIC_API_KEY_ENV,
        };
        match auth {
            [(managed, on), (key, secret)]
                if managed == CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST_ENV
                    && on.as_str() == "1"
                    && key == expected_name
                    && !secret.is_empty() =>
            {
                Ok(())
            }
            _ => Err(Error::AuthMethodMismatch),
        }
    }

    /// Complete environment for a child launched with env_clear().
    pub fn launch_environment(
        &self,
        arguments: &[String],
        configured: &[(String, String)],
        ambient: &[(String, String)],
    ) -> Result<Vec<(String, String)>, Error> {
        assert_no_bare_flag(arguments)?;
        self.check_invariants()?;
        let mut environment = base_environment(ambient, configured);
        for (name, value) in &self.env_overrides {
            environment.insert(name.clone(), value.as_str().to_owned());
        }
        Ok(environment.into_iter().collect())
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
