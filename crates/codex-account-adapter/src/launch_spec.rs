use crate::{CodexAdapterError as Error, ProfileHomeSpec};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
use switchboard_account_contracts::{DoorEpoch, LaunchMode};

/// What Codex itself reads to choose an account, an address, a folder or a server. An
/// account's server and its login get everything else that the owner's programs get. Codex
/// reads these names at `ca21fe65` (18 November 2026); look again when it is updated.
pub const CONFLICTING_ENVIRONMENT: [&str; 39] = [
    // Another account.
    "OPENAI_API_KEY",
    "OPENAI_ORGANIZATION",
    "OPENAI_PROJECT",
    "CODEX_API_KEY",
    "CODEX_ACCESS_TOKEN",
    "CODEX_CONNECTORS_TOKEN",
    "CODEX_GUARDIAN_DECISIONS_API_KEY",
    "CODEX_ROUTER_TOKEN",
    "OPENAI_FEDERATION_RULE_ID",
    "OPENAI_IDENTITY_TOKEN_FILE",
    "OPENAI_IDENTITY_TOKEN_SOURCE",
    "OPENAI_SPIFFE_AUDIENCE",
    "OPENAI_SPIFFE_ID",
    "OPENAI_WORKLOAD_IDENTITY_CONTEXT",
    // Another address.
    "OPENAI_BASE_URL",
    "CODEX_AUTHAPI_BASE_URL",
    "CODEX_AGENT_IDENTITY_AUTHAPI_BASE_URL",
    "CODEX_AGENT_IDENTITY_JWKS_BASE_URL",
    "CODEX_APP_SERVER_CHATGPT_BASE_URL",
    "CODEX_APP_SERVER_DEV_OPEN_APP_URL",
    "CODEX_APP_SERVER_LOGIN_CLIENT_ID",
    "CODEX_APP_SERVER_LOGIN_ISSUER",
    "CODEX_OSS_BASE_URL",
    "CODEX_OSS_PORT",
    "CODEX_REFRESH_TOKEN_URL_OVERRIDE",
    "CODEX_REVOKE_TOKEN_URL_OVERRIDE",
    // Another folder or configuration.
    "CODEX_HOME",
    "CODEX_SQLITE_HOME",
    "CODEX_ROLLOUT_TRACE_ROOT",
    "CODEX_APP_SERVER_DISABLE_MANAGED_CONFIG",
    "CODEX_APP_SERVER_MANAGED_CONFIG_PATH",
    "CODEX_APP_SERVER_TEST_USER_CONFIG_FILE",
    // Another server.
    "CODEX_APP_SERVER_USE_LOCAL_DAEMON",
    "CODEX_EXEC_SERVER_URL",
    "CODEX_EXEC_SERVER_NOISE_AUTH_TOKEN",
    "CODEX_EXEC_SERVER_NOISE_CHATGPT_ACCOUNT_ID",
    "CODEX_EXEC_SERVER_NOISE_ENVIRONMENT_ID",
    "CODEX_EXEC_SERVER_NOISE_REGISTRY_URL",
    "CODEX_DAEMON_SHUTDOWN_SOCKET",
];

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
