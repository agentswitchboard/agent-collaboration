//! Finds the `agy` the account checks and every worker run.
use crate::ExternalProviderLaunch;
use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

fn executable_file(path: &Path) -> bool {
    path.is_absolute()
        && path.is_file()
        && rustix::fs::accessat(
            rustix::fs::CWD,
            path,
            rustix::fs::Access::EXEC_OK,
            rustix::fs::AtFlags::EACCESS,
        )
        .is_ok()
}

pub(super) fn resolve_executable(launch: &ExternalProviderLaunch) -> Option<PathBuf> {
    let name = &launch.executable;
    if name.is_absolute() {
        return executable_file(name).then(|| name.clone());
    }
    let configured = launch
        .environment
        .iter()
        .rev()
        .find(|(key, _)| key == "PATH")
        .map(|(_, v)| OsStr::new(v));
    let inherited = env::var_os("PATH");
    let local = if configured.is_none() {
        env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/bin"))
    } else {
        None
    };
    configured
        .or(inherited.as_deref())
        .into_iter()
        .flat_map(env::split_paths)
        .chain(local)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|path| executable_file(path))
}
