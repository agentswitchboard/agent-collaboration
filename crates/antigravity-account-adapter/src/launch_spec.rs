//! The process environment and the separate ACP authentication message.
use crate::{AntigravityAdapterError as Error, AntigravityProfileHome, GEMINI_API_KEY_KIND};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_account_contracts::{AccountProfileId, DoorEpoch, LaunchMode};
use switchboard_credential_custody::HarnessToken;

pub const AGY_FORCE_FILE_TOKEN_STORAGE_ENV: &str = "AGY_CLI_FORCE_FILE_TOKEN_STORAGE";
pub const GEMINI_API_KEY_ENV: &str = "GEMINI_API_KEY";
pub const STRIPPED_LAUNCH_ENV: [&str; 7] = [
    "GOOGLE_GEMINI_BASE_URL",
    GEMINI_API_KEY_ENV,
    "GOOGLE_API_KEY",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "GOOGLE_VERTEX_BASE_URL",
    "CODEX_ROUTER_TOKEN",
    "GEMINI_HOME",
];

pub(crate) fn provider_environment(
    ambient: impl IntoIterator<Item = (String, String)>,
) -> BTreeMap<String, String> {
    ambient
        .into_iter()
        .filter(|(name, _)| !STRIPPED_LAUNCH_ENV.contains(&name.as_str()))
        .collect()
}

#[derive(Debug, Clone)]
pub(crate) enum AntigravityCredentialSource {
    OAuth,
    ApiKey(Arc<HarnessToken>),
}

impl AntigravityCredentialSource {
    pub(crate) fn api_key(&self) -> Option<&HarnessToken> {
        match self {
            Self::OAuth => None,
            Self::ApiKey(key) => Some(key),
        }
    }
}

#[derive(Serialize)]
struct AuthenticateParams<'a> {
    #[serde(rename = "methodId")]
    method_id: &'static str,
    #[serde(rename = "_meta")]
    meta: AuthenticateMeta<'a>,
}

#[derive(Serialize)]
struct AuthenticateMeta<'a> {
    #[serde(rename = "apiKey")]
    api_key: &'a str,
}

/// Only the ACP authentication parameters can serialize the profile's sealed key.
#[derive(Debug, Clone)]
pub struct AntigravityLaunchSpec {
    pub profile_id: AccountProfileId,
    pub epoch: DoorEpoch,
    pub mode: LaunchMode,
    pub profile_home: PathBuf,
    pub arguments: Vec<String>,
    pub read_only_skill_roots: Vec<PathBuf>,
    credential_source: AntigravityCredentialSource,
}

fn acp_arguments(gemini_dir: &Path) -> Result<Vec<String>, Error> {
    let path = gemini_dir
        .to_str()
        .filter(|_| gemini_dir.is_absolute())
        .ok_or(Error::InvalidProfileDirectory {
            reason: "expected absolute UTF-8 Gemini directory",
        })?;
    Ok(vec![
        "acp".to_owned(),
        "--gemini-dir".to_owned(),
        path.to_owned(),
        "--app-data-dir".to_owned(),
        "app-data".to_owned(),
    ])
}

impl AntigravityLaunchSpec {
    /// The settings the program starts on: the person's, as the profile has them.
    ///
    /// # Errors
    /// The file cannot be read, or is not JSON.
    pub fn settings(&self) -> Result<serde_json::Value, Error> {
        let path = self.profile_home.join("gemini/app-data/settings.json");
        match std::fs::read(path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| Error::InvalidProfileDirectory {
                    reason: "invalid Gemini JSON configuration",
                })
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(serde_json::Value::Null)
            }
            Err(error) => Err(error.into()),
        }
    }
}

pub(crate) fn build_launch_spec(
    home: &AntigravityProfileHome,
    epoch: DoorEpoch,
    mode: LaunchMode,
    credential_source: AntigravityCredentialSource,
) -> Result<AntigravityLaunchSpec, Error> {
    Ok(AntigravityLaunchSpec {
        profile_id: home.profile_id,
        epoch,
        mode,
        profile_home: home.home.clone(),
        arguments: acp_arguments(&home.gemini_dir)?,
        read_only_skill_roots: home.skill_roots.clone(),
        credential_source,
    })
}

/// The arguments and environment of an `agy acp` in an empty folder without an account,
/// started only to learn what it can do. It sees neither the user's home nor a credential.
pub fn signed_out_launch(
    folder: &Path,
    configured: &[(String, String)],
    ambient: &[(String, String)],
) -> Result<SignedOutLaunch, Error> {
    let arguments = acp_arguments(&folder.join("gemini"))?;
    let home = folder.to_str().ok_or(Error::InvalidProfileDirectory {
        reason: "folder is not UTF-8",
    })?;
    let ambient = ambient
        .iter()
        .filter(|(name, _)| SIGNED_OUT_AMBIENT.contains(&name.as_str()));
    let mut environment = provider_environment(ambient.chain(configured).cloned());
    environment.insert("HOME".to_owned(), home.to_owned());
    environment.insert(AGY_FORCE_FILE_TOKEN_STORAGE_ENV.to_owned(), "1".to_owned());
    Ok(SignedOutLaunch {
        arguments,
        environment: environment.into_iter().collect(),
    })
}

/// What a program needs from the Host to run at all.
const SIGNED_OUT_AMBIENT: [&str; 5] = ["PATH", "LANG", "LC_ALL", "TMPDIR", "USER"];

#[derive(Debug)]
pub struct SignedOutLaunch {
    pub arguments: Vec<String>,
    pub environment: Vec<(String, String)>,
}

impl AntigravityLaunchSpec {
    /// Owned by the ACP behavior until the worker connection closes.
    pub fn acp_api_key(&self) -> Option<zeroize::Zeroizing<String>> {
        self.credential_source
            .api_key()
            .map(|key| zeroize::Zeroizing::new(key.expose_secret().to_owned()))
    }

    /// Send these parameters with ACP `authenticate` after initialization and before
    /// creating or restoring a session. OAuth already uses the CLI's own login.
    pub fn acp_authenticate_params(&self) -> Option<impl Serialize + '_> {
        match &self.credential_source {
            AntigravityCredentialSource::OAuth => None,
            AntigravityCredentialSource::ApiKey(key) => Some(AuthenticateParams {
                method_id: GEMINI_API_KEY_KIND,
                meta: AuthenticateMeta {
                    api_key: key.expose_secret(),
                },
            }),
        }
    }

    /// Apply to a cleared process environment. Even a configured key must not
    /// escape into the shells that an ACP worker starts.
    pub fn launch_environment(
        &self,
        configured: &[(String, String)],
        ambient: &[(String, String)],
    ) -> Result<Vec<(String, String)>, Error> {
        if self.arguments != acp_arguments(&self.profile_home.join("gemini"))? {
            return Err(Error::InvalidProfileDirectory {
                reason: "launch arguments redirect the profile",
            });
        }
        let mut environment = provider_environment(ambient.iter().chain(configured).cloned());
        if matches!(self.credential_source, AntigravityCredentialSource::OAuth) {
            environment.insert(AGY_FORCE_FILE_TOKEN_STORAGE_ENV.to_owned(), "1".to_owned());
        }
        Ok(environment.into_iter().collect())
    }

    pub(crate) fn matches_home(&self, home: &AntigravityProfileHome) -> bool {
        self.profile_id == home.profile_id
            && self.profile_home == home.home
            && self.read_only_skill_roots == home.skill_roots
            && acp_arguments(&home.gemini_dir).is_ok_and(|args| args == self.arguments)
    }
}

#[cfg(test)]
#[path = "launch_spec_test.rs"]
mod tests;
