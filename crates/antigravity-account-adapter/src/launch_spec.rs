//! Pure-data launch specification and the launch-environment policy it implies.
use crate::{AntigravityAdapterError as Error, AntigravityProfileHome};
use std::{fmt, path::PathBuf};
use switchboard_account_contracts::{AccountProfileId, DoorEpoch, LaunchMode, LeaseId};
use zeroize::Zeroizing;

pub const HOME_ENV: &str = "HOME";
pub const AGY_FORCE_FILE_TOKEN_STORAGE_ENV: &str = "AGY_CLI_FORCE_FILE_TOKEN_STORAGE";
pub const GEMINI_API_KEY_ENV: &str = "GEMINI_API_KEY";
pub const GOOGLE_API_KEY_ENV: &str = "GOOGLE_API_KEY";
pub const GOOGLE_APPLICATION_CREDENTIALS_ENV: &str = "GOOGLE_APPLICATION_CREDENTIALS";
/// A commercial gateway lease points the Gemini client here with the bearer as its key.
pub const GATEWAY_BASE_URL_ENV: &str = "GOOGLE_GEMINI_BASE_URL";
const FILE_TOKEN_STORAGE_ON: &str = "1";
const LOG_FILE: &str = "acp.log";
/// `agy` keeps its workspace list and rules per process, not per session. Sharing one process
/// puts every session's folders into every prompt and discards the prompt cache.
const PROCESS_PER_SESSION_FLAG: &str = "--process-per-session";

/// Removed from every configured and ambient source before the profile's own values apply,
/// so no ambient Google credential reaches a personal OAuth launch and no source moves `HOME`.
pub const STRIPPED_LAUNCH_ENV: [&str; 8] = [
    GEMINI_API_KEY_ENV,
    GOOGLE_API_KEY_ENV,
    GOOGLE_APPLICATION_CREDENTIALS_ENV,
    "GOOGLE_CLOUD_PROJECT",
    "VERTEX_PROJECT",
    "VERTEX_LOCATION",
    HOME_ENV,
    AGY_FORCE_FILE_TOKEN_STORAGE_ENV,
];
/// Whole families of Google, Vertex, and Rex configuration are stripped the same way.
pub const STRIPPED_ENV_PREFIXES: [&str; 3] = ["GOOGLE_", "VERTEX_", "REX_"];

/// The only ambient variables an `agy` child inherits from the Host process. `HOME`
/// is never inherited: the profile pins its own.
pub const LAUNCH_ENV_ALLOWLIST: [&str; 13] = [
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "TMPDIR",
    "USER",
    "LOGNAME",
    "SHELL",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "DEVELOPER_DIR",
    "SSH_AUTH_SOCK",
];

pub fn is_stripped_variable(name: &str) -> bool {
    STRIPPED_LAUNCH_ENV.contains(&name)
        || STRIPPED_ENV_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// Keep only allowlisted, unstripped ambient variables. The Host supplies its environment.
pub fn filter_launch_allowlist(
    ambient: impl IntoIterator<Item = (String, String)>,
) -> Vec<(String, String)> {
    ambient
        .into_iter()
        .filter(|(name, _)| {
            LAUNCH_ENV_ALLOWLIST.contains(&name.as_str()) && !is_stripped_variable(name)
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommercialDeliveryKind {
    GatewayBearer,
    ShortLivedCloudSts,
    DirectApiKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AntigravityCredentialSource {
    /// `agy login` state inside the isolated home; no credential variable is set.
    PersonalOAuthLogin,
    /// The owner's sealed Gemini API key delivered as `GEMINI_API_KEY`.
    PersonalApiKey,
    /// A commercial vault lease, held only in memory.
    CommercialLease {
        lease_id: LeaseId,
        expires_at_ms: i64,
        delivery: CommercialDeliveryKind,
    },
}

/// What an `agy acp` child needs. Deliberately not `Serialize`; `Debug` names variables only.
#[derive(Clone, PartialEq, Eq)]
pub struct AntigravityLaunchSpec {
    pub profile_id: AccountProfileId,
    pub epoch: DoorEpoch,
    pub mode: LaunchMode,
    pub profile_home: PathBuf,
    pub app_data_dir_relative: String,
    pub arguments: Vec<String>,
    pub env_overrides: Vec<(String, Zeroizing<String>)>,
    pub strip_env_vars: Vec<&'static str>,
    pub read_only_skill_roots: Vec<PathBuf>,
    pub credential_source: AntigravityCredentialSource,
}

impl fmt::Debug for AntigravityLaunchSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let overrides: Vec<_> = self
            .env_overrides
            .iter()
            .map(|(name, _)| format!("{name}=[redacted]"))
            .collect();
        f.debug_struct("AntigravityLaunchSpec")
            .field("profile_id", &self.profile_id)
            .field("epoch", &self.epoch)
            .field("mode", &self.mode)
            .field("profile_home", &self.profile_home)
            .field("app_data_dir_relative", &self.app_data_dir_relative)
            .field("arguments", &self.arguments)
            .field("env_overrides", &overrides)
            .field("strip_env_vars", &self.strip_env_vars)
            .field("read_only_skill_roots", &self.read_only_skill_roots)
            .field("credential_source", &self.credential_source)
            .finish()
    }
}

pub(crate) fn validate_variable_name(name: &str) -> Result<(), Error> {
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    if !valid
        || matches!(
            name,
            HOME_ENV | AGY_FORCE_FILE_TOKEN_STORAGE_ENV | "PATH" | "AGY_EXECUTABLE"
        )
    {
        return Err(Error::InvalidLeaseVariable);
    }
    Ok(())
}

pub(crate) fn validate_credentials(
    credentials: &[(String, Zeroizing<String>)],
) -> Result<(), Error> {
    let mut names = std::collections::BTreeSet::new();
    for (name, value) in credentials {
        validate_variable_name(name)?;
        if !names.insert(name) || value.contains('\0') {
            return Err(Error::InvalidLeaseVariable);
        }
    }
    Ok(())
}

fn set(environment: &mut Vec<(String, String)>, name: &str, value: &str) {
    environment.retain(|(existing, _)| existing != name);
    environment.push((name.to_owned(), value.to_owned()));
}

fn utf8(path: &std::path::Path) -> Result<&str, Error> {
    path.to_str().ok_or(Error::InvalidProfileDirectory {
        reason: "profile path is not UTF-8",
    })
}

/// `acp --process-per-session --gemini-dir <host> --app-data-dir <relative> --disable-telemetry --log-file <home>/acp.log`.
fn acp_arguments(
    home: &AntigravityProfileHome,
    host_gemini_dir: &std::path::Path,
    app_data_dir_relative: &str,
) -> Result<Vec<String>, Error> {
    Ok(vec![
        "acp".to_owned(),
        PROCESS_PER_SESSION_FLAG.to_owned(),
        "--gemini-dir".to_owned(),
        utf8(host_gemini_dir)?.to_owned(),
        "--app-data-dir".to_owned(),
        app_data_dir_relative.to_owned(),
        "--disable-telemetry".to_owned(),
        "--log-file".to_owned(),
        utf8(&home.home.join(LOG_FILE))?.to_owned(),
    ])
}

/// Build the specification. Credentials come first; `HOME` and file token storage are
/// pinned after them, and a credential naming either is refused, so no lease redirects the home.
pub(crate) fn build_launch_spec(
    home: &AntigravityProfileHome,
    host_gemini_dir: &std::path::Path,
    app_data_dir_relative: String,
    epoch: DoorEpoch,
    mode: LaunchMode,
    credential_source: AntigravityCredentialSource,
    credentials: Vec<(String, Zeroizing<String>)>,
) -> Result<AntigravityLaunchSpec, Error> {
    validate_credentials(&credentials)?;
    let mut env_overrides = credentials;
    env_overrides.push((
        HOME_ENV.to_owned(),
        Zeroizing::new(utf8(&home.home)?.to_owned()),
    ));
    env_overrides.push((
        AGY_FORCE_FILE_TOKEN_STORAGE_ENV.to_owned(),
        Zeroizing::new(FILE_TOKEN_STORAGE_ON.to_owned()),
    ));
    Ok(AntigravityLaunchSpec {
        profile_id: home.profile_id,
        epoch,
        mode,
        profile_home: home.home.clone(),
        arguments: acp_arguments(home, host_gemini_dir, &app_data_dir_relative)?,
        app_data_dir_relative,
        env_overrides,
        strip_env_vars: STRIPPED_LAUNCH_ENV.to_vec(),
        read_only_skill_roots: home.skill_roots.clone(),
        credential_source,
    })
}

impl AntigravityLaunchSpec {
    pub(crate) fn check_lease(&self, now_ms: i64) -> Result<(), Error> {
        if let AntigravityCredentialSource::CommercialLease { expires_at_ms, .. } =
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

    fn pinned_once(&self, name: &str, expected: &str) -> bool {
        let values: Vec<_> = self
            .env_overrides
            .iter()
            .filter(|(existing, _)| existing == name)
            .collect();
        matches!(values.as_slice(), [(_, value)] if value.as_str() == expected)
    }

    fn check_invariants(&self) -> Result<(), Error> {
        let home_pinned = self
            .profile_home
            .to_str()
            .is_some_and(|home| self.pinned_once(HOME_ENV, home));
        let storage_pinned =
            self.pinned_once(AGY_FORCE_FILE_TOKEN_STORAGE_ENV, FILE_TOKEN_STORAGE_ON);
        let strips_all = STRIPPED_LAUNCH_ENV
            .iter()
            .all(|name| self.strip_env_vars.contains(name));
        let app_data = self
            .arguments
            .windows(2)
            .any(|pair| matches!(pair, [flag, value] if flag == "--app-data-dir" && *value == self.app_data_dir_relative));
        if !home_pinned || !storage_pinned || !strips_all || !app_data {
            return Err(Error::InvalidProfileDirectory {
                reason: "launch specification lost its pinned home, token storage or strip list",
            });
        }
        Ok(())
    }

    /// The complete child environment for a cleared, allowlisted launch: allowlisted
    /// ambient values, then configured values, then this profile's own values. Stripped
    /// names never survive from the first two sources.
    pub fn launch_environment(
        &self,
        configured: &[(String, String)],
        ambient: &[(String, String)],
    ) -> Result<Vec<(String, String)>, Error> {
        self.check_invariants()?;
        let stripped =
            |name: &str| is_stripped_variable(name) || self.strip_env_vars.contains(&name);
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
    pub(crate) fn matches_home(&self, home: &AntigravityProfileHome) -> bool {
        self.profile_id == home.profile_id
            && self.profile_home == home.home
            && self.read_only_skill_roots == home.skill_roots
            && self.check_invariants().is_ok()
    }
}

#[cfg(test)]
#[path = "launch_spec_test.rs"]
mod tests;
