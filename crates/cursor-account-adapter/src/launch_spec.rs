use crate::{CursorAdapterError as Error, CursorProfileHome};
use std::{ffi::OsString, fmt};
use switchboard_account_contracts::{AccountProfileId, DoorEpoch, LaunchMode};
use zeroize::Zeroizing;

pub struct CursorLaunchEnvironment(Zeroizing<Vec<(String, String)>>);
impl fmt::Debug for CursorLaunchEnvironment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CursorLaunchEnvironment([redacted])")
    }
}
impl CursorLaunchEnvironment {
    pub fn entries(&self) -> &[(String, String)] {
        &self.0
    }
    pub(crate) fn set_personal_key(&mut self, key: &str) -> Result<(), Error> {
        if key.trim().is_empty() || key.chars().any(char::is_control) {
            return Err(Error::InvalidApiKey);
        }
        self.0.push(("CURSOR_API_KEY".into(), key.into()));
        Ok(())
    }
    fn from_ambient(ambient: impl Iterator<Item = (OsString, OsString)>) -> Result<Self, Error> {
        let mut entries = Zeroizing::new(Vec::new());
        for (name, value) in ambient {
            let name = name.into_string().map_err(|_| Error::Unavailable)?;
            if matches!(
                name.as_str(),
                "CURSOR_API_KEY"
                    | "CURSOR_API_ENDPOINT"
                    | "CURSOR_API_KEY_FILE"
                    | "CURSOR_CONFIG"
                    | "AGENT_CLI_CREDENTIAL_STORE"
                    | "CODEX_ROUTER_TOKEN"
                    | "XDG_CONFIG_HOME"
                    | "XDG_DATA_HOME"
                    | "NO_OPEN_BROWSER"
            ) {
                continue;
            }
            entries.push((name, value.into_string().map_err(|_| Error::Unavailable)?));
        }
        Ok(Self(entries))
    }

    pub(crate) fn isolated(home: &CursorProfileHome) -> Result<Self, Error> {
        let Self(mut entries) = Self::from_ambient(std::env::vars_os())?;
        entries.push(("NO_OPEN_BROWSER".into(), "1".into()));
        for (name, path) in [
            ("XDG_CONFIG_HOME", home.xdg_config()),
            ("XDG_DATA_HOME", home.xdg_data()),
        ] {
            entries.push((
                name.to_owned(),
                path.into_os_string()
                    .into_string()
                    .map_err(|_| Error::UnsafeDirectory)?,
            ));
        }
        Ok(Self(entries))
    }
}

#[derive(Debug)]
pub struct CursorLaunchSpec {
    pub home: CursorProfileHome,
    pub read_only_skill_roots: Vec<std::path::PathBuf>,
    pub arguments: Vec<String>,
    pub environment: CursorLaunchEnvironment,
    pub mode: LaunchMode,
    pub door_epoch: DoorEpoch,
    pub(crate) session: Option<workspace_ids::SessionRef>,
}
impl CursorLaunchSpec {
    pub fn profile_id(&self) -> AccountProfileId {
        self.home.profile_id()
    }
    pub(crate) fn prepare(
        home: CursorProfileHome,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<Self, Error> {
        let environment = CursorLaunchEnvironment::isolated(&home)?;
        let arguments = vec![
            "--plugin-dir".into(),
            home.plugin_dir()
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
