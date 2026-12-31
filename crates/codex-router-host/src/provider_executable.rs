//! Resolve a configured program before a managed worker clears its environment.
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};
pub(crate) fn resolve_account_executable(
    executable: &Path,
    search_path: Option<&OsStr>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    if executable.is_absolute() {
        return Some(executable.to_owned());
    }
    let mut directories = search_path
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| dir.is_absolute())
        .collect::<Vec<_>>();
    if let Some(local) = home
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(".local/bin"))
        && !directories.contains(&local)
    {
        directories.push(local);
    }
    directories
        .into_iter()
        .map(|dir| dir.join(executable))
        .find(|path| {
            path.metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}
