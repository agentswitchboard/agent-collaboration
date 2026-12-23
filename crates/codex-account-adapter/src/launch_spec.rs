use crate::ProfileHomeSpec;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
use switchboard_account_contracts::{DoorEpoch, LaunchMode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexLaunchSpec {
    pub executable: PathBuf,
    pub codex_home: PathBuf,
    pub socket_path: PathBuf,
    pub arguments: Vec<OsString>,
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
    arguments.push("app-server".into());
    let mut environment = vec![("CODEX_HOME".into(), home.root_dir.clone().into_os_string())];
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
        executable: executable.to_owned(),
        codex_home: home.root_dir.clone(),
        socket_path: home.socket_path.clone(),
        arguments,
        environment,
        door_epoch,
        mode,
    }
}

impl CodexLaunchSpec {
    // The supervisor consumes argv and environment. Checking only the metadata
    // would let a sibling's CODEX_HOME survive an otherwise correct restore.
    pub(crate) fn matches_home_spec(&self, expected: &ProfileHomeSpec) -> bool {
        let remote_control = self.arguments.iter().any(|arg| arg == "--remote-control");
        self.codex_home == expected.root_dir
            && self.socket_path == expected.socket_path
            && *self
                == build_launch_spec(
                    &self.executable,
                    expected,
                    self.door_epoch,
                    self.mode.clone(),
                    remote_control,
                )
    }
}
