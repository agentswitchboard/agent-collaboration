//! Provider launch inputs preserved in the private debug Host marker.
use codex_router_host::ExternalProviderLaunchBinding;
use serde::{Deserialize, Serialize};
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProviderCommand {
    pub(crate) executable: PathBuf,
    pub(crate) arguments: Vec<String>,
}

impl ProviderCommand {
    /// Record both files so a resumed proof checks the Node and SDK inputs.
    pub(crate) fn claude_sdk(path: PathBuf) -> Result<Self, &'static str> {
        if !path.is_absolute() {
            return Err("--claude-sdk-path must be absolute");
        }
        let module = if path.is_dir() {
            path.join("sdk.mjs")
        } else {
            path
        };
        let sdk = module
            .into_os_string()
            .into_string()
            .map_err(|_| "SDK path must be UTF-8")?;
        let search = std::env::var_os("PATH").ok_or("missing PATH for Node")?;
        let executable = std::env::split_paths(&search)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("node"))
            .find(|path| {
                path.metadata()
                    .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
            })
            .ok_or("Claude requires Node on PATH")?;
        Ok(Self {
            executable,
            arguments: vec![sdk],
        })
    }

    pub(crate) fn claude_binding(&self) -> Result<ExternalProviderLaunchBinding, &'static str> {
        let [sdk] = self.arguments.as_slice() else {
            return Err("expected exactly one Claude SDK path");
        };
        let mut binding =
            ExternalProviderLaunchBinding::claude(self.executable.clone(), Vec::new())?;
        binding
            .launch
            .environment
            .push(("SWITCHBOARD_CLAUDE_SDK_PATH".into(), sdk.clone()));
        Ok(binding)
    }
}
