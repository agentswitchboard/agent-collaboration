use crate::{GrokAdapterError as Error, GrokProfileHome};
use std::{ffi::OsString, fmt};
use switchboard_account_contracts::{AccountProfileId, DoorEpoch, LaunchMode};
use zeroize::Zeroizing;

pub struct GrokLaunchEnvironment(Zeroizing<Vec<(String, String)>>);
impl fmt::Debug for GrokLaunchEnvironment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GrokLaunchEnvironment([redacted])")
    }
}
impl GrokLaunchEnvironment {
    pub fn entries(&self) -> &[(String, String)] {
        &self.0
    }
    pub(crate) fn set_personal_key(&mut self, key: &str) -> Result<(), Error> {
        if key.trim().is_empty() || key.chars().any(char::is_control) {
            return Err(Error::InvalidApiKey);
        }
        self.0.push(("XAI_API_KEY".into(), key.into()));
        Ok(())
    }
    fn from_ambient(ambient: impl Iterator<Item = (OsString, OsString)>) -> Result<Self, Error> {
        let mut entries = Zeroizing::new(Vec::new());
        for (name, value) in ambient {
            let name = name.into_string().map_err(|_| Error::Unavailable)?;
            if matches!(
                name.as_str(),
                "GROK_HOME"
                    | "GROK_AUTH"
                    | "GROK_AUTH_PATH"
                    | "GROK_AUTH_PROVIDER_COMMAND"
                    | "GROK_API_KEY"
                    | "GROK_CODE_XAI_API_KEY"
                    | "XAI_API_KEY"
                    | "XAI_BASE_URL"
                    | "GROK_DISABLE_API_KEY_AUTH"
                    | "GROK_XAI_API_BASE_URL"
                    | "GROK_CLI_CHAT_PROXY_BASE_URL"
                    | "GROK_MODELS_BASE_URL"
                    | "GROK_MODELS_LIST_URL"
                    | "GROK_OAUTH2_ISSUER"
                    | "CODEX_ROUTER_TOKEN"
            ) {
                continue;
            }
            entries.push((name, value.into_string().map_err(|_| Error::Unavailable)?));
        }
        Ok(Self(entries))
    }

    pub(crate) fn isolated(home: &GrokProfileHome) -> Result<Self, Error> {
        let Self(mut entries) = Self::from_ambient(std::env::vars_os())?;
        entries.push((
            "GROK_HOME".into(),
            home.root()
                .to_str()
                .ok_or(Error::UnsafeDirectory)?
                .to_owned(),
        ));
        Ok(Self(entries))
    }
}

#[derive(Debug)]
pub struct GrokLaunchSpec {
    pub home: GrokProfileHome,
    pub read_only_skill_roots: Vec<std::path::PathBuf>,
    pub arguments: Vec<String>,
    pub environment: GrokLaunchEnvironment,
    pub mode: LaunchMode,
    pub door_epoch: DoorEpoch,
    pub(crate) session: Option<workspace_ids::SessionRef>,
}
impl GrokLaunchSpec {
    pub fn profile_id(&self) -> AccountProfileId {
        self.home.profile_id()
    }
    pub(crate) fn prepare(
        home: GrokProfileHome,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<Self, Error> {
        let environment = GrokLaunchEnvironment::isolated(&home)?;
        let arguments = vec![
            "--leader-socket".into(),
            home.leader_socket()
                .into_os_string()
                .into_string()
                .map_err(|_| Error::UnsafeDirectory)?,
        ];
        Ok(Self {
            read_only_skill_roots: home.read_only_skill_roots.clone(),
            home,
            arguments,
            environment,
            mode,
            door_epoch: epoch,
            session: None,
        })
    }
}

#[cfg(test)]
#[path = "launch_spec_test.rs"]
mod tests;
