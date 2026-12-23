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
    pub(crate) fn matches_profile(
        &self,
        profile_id: switchboard_account_contracts::AccountProfileId,
    ) -> bool {
        use switchboard_account_contracts::ProfileHomeKind;
        let Some(root) = self.socket_path.parent().and_then(Path::parent) else {
            return false;
        };
        if !crate::socket_path_for(root, profile_id).is_ok_and(|path| path == self.socket_path) {
            return false;
        }
        let profiles = root.join("harness-profiles");
        let kind = if self.codex_home.starts_with(&profiles) {
            if self.codex_home != profiles.join(String::from(profile_id)) {
                return false;
            }
            ProfileHomeKind::ManagedIsolated
        } else {
            ProfileHomeKind::DefaultHome
        };
        let home = ProfileHomeSpec {
            profile_id,
            kind,
            root_dir: self.codex_home.clone(),
            socket_path: self.socket_path.clone(),
        };
        let remote_control = self.arguments.iter().any(|arg| arg == "--remote-control");
        *self
            == build_launch_spec(
                &self.executable,
                &home,
                self.door_epoch,
                self.mode.clone(),
                remote_control,
            )
    }
}
