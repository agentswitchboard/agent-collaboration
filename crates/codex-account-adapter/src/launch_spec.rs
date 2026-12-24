use crate::{CodexAdapterError as Error, ProfileHomeSpec};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
use switchboard_account_contracts::{DoorEpoch, LaunchMode};

const CONFLICTING_ENVIRONMENT: [&str; 8] = [
    "OPENAI_BASE_URL",
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "CODEX_ACCESS_TOKEN",
    "CODEX_AUTHAPI_BASE_URL",
    "CODEX_SQLITE_HOME",
    "CODEX_ROUTER_TOKEN",
    "CODEX_HOME",
];

pub(crate) fn api_key_login_hint(home: &Path, executable: &Path) -> Result<String, Error> {
    let quote_path = |path: &Path| {
        path.to_str().map(|text| text.replace('\'', "'\\''")).ok_or(
            Error::InvalidProfileDirectory {
                reason: "non-UTF-8 login path",
            },
        )
    };
    let mut command = String::from("env");
    for name in CONFLICTING_ENVIRONMENT {
        command.push_str(" -u ");
        command.push_str(name);
    }
    let home = quote_path(home)?;
    let executable = quote_path(executable)?;
    Ok(format!(
        r#"{command} CODEX_HOME='{home}' '{executable}' -c 'cli_auth_credentials_store="file"' login --with-api-key"#
    ))
}

pub(crate) fn launch_environment(
    ambient: impl Iterator<Item = (OsString, OsString)>,
    home: &Path,
) -> Vec<(OsString, OsString)> {
    ambient
        .filter(|(name, _)| !CONFLICTING_ENVIRONMENT.iter().any(|key| name == *key))
        .chain([("CODEX_HOME".into(), home.as_os_str().to_owned())])
        .collect()
}

#[derive(Clone, PartialEq, Eq)]
pub struct CodexLaunchSpec {
    pub read_only_skill_roots: Vec<PathBuf>,
    default_codex_home: Option<PathBuf>,
    pub executable: PathBuf,
    pub codex_home: PathBuf,
    pub socket_path: PathBuf,
    pub arguments: Vec<OsString>,
    /// Complete child environment. Clear inheritance before applying these entries.
    pub environment: Vec<(OsString, OsString)>,
    pub door_epoch: DoorEpoch,
    pub mode: LaunchMode,
}

pub fn build_launch_spec(
    executable: &Path,
    home: &ProfileHomeSpec,
    door_epoch: DoorEpoch,
    mode: LaunchMode,
    remote_control: bool,
) -> CodexLaunchSpec {
    let mut arguments: Vec<OsString> = Vec::new();
    for setting in codex_native_integration::router_permission_profile_overrides() {
        arguments.extend(["-c".into(), setting.into()]);
    }
    arguments.extend([
        "-c".into(),
        r#"cli_auth_credentials_store="file""#.into(),
        "app-server".into(),
    ]);
    let mut environment = launch_environment(std::env::vars_os(), &home.root_dir);
    if remote_control {
        arguments.push("--remote-control".into());
    } else {
        environment.push((
            "CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED".into(),
            "1".into(),
        ));
    }
    let mut endpoint = OsString::from("unix://");
    endpoint.push(&home.socket_path);
    arguments.extend(["--listen".into(), endpoint]);
    CodexLaunchSpec {
        read_only_skill_roots: vec![home.skills_root()],
        default_codex_home: None,
        executable: executable.to_owned(),
        codex_home: home.root_dir.clone(),
        socket_path: home.socket_path.clone(),
        arguments,
        environment,
        door_epoch,
        mode,
    }
}

impl std::fmt::Debug for CodexLaunchSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodexLaunchSpec")
            .field("door_epoch", &self.door_epoch)
            .field("mode", &self.mode)
            .field("environment", &"[redacted]")
            .finish_non_exhaustive()
    }
}

impl CodexLaunchSpec {
    pub(crate) fn bind_skill_roots(
        &mut self,
        home: &ProfileHomeSpec,
        default_codex_home: &Path,
    ) -> Result<(), Error> {
        self.read_only_skill_roots = home.launch_roots(default_codex_home)?;
        self.default_codex_home = Some(default_codex_home.to_owned());
        Ok(())
    }

    // Re-resolve against the registered door. Standalone CLI specs have no ambient home.
    pub(crate) fn expected_skill_roots(
        &self,
        home: &ProfileHomeSpec,
    ) -> Result<Vec<PathBuf>, Error> {
        match &self.default_codex_home {
            Some(default_home) => home.launch_roots(default_home),
            None => Ok(vec![home.skills_root()]),
        }
    }

    // The supervisor consumes argv and environment. Checking only the metadata
    // would let a sibling's CODEX_HOME survive an otherwise correct restore.
    pub(crate) fn matches_home_spec(
        &self,
        expected: &ProfileHomeSpec,
        expected_skill_roots: &[PathBuf],
    ) -> bool {
        let remote_control = self.arguments.iter().any(|arg| arg == "--remote-control");
        let base = build_launch_spec(
            &self.executable,
            expected,
            self.door_epoch,
            self.mode.clone(),
            remote_control,
        );
        self.codex_home == expected.root_dir
            && self.read_only_skill_roots == expected_skill_roots
            && self.socket_path == expected.socket_path
            && self.arguments == base.arguments
            && self.environment == base.environment
    }
}

#[cfg(test)]
#[path = "launch_spec_test.rs"]
mod tests;
