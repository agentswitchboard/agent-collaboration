//! An empty private folder in which a program is started once, without an account, to
//! learn what it can do. The folder and all the program wrote are deleted afterwards.
use std::path::{Path, PathBuf};
use switchboard_credential_custody::ensure_private_directory;

pub(crate) struct CapabilityHome(PathBuf);

impl CapabilityHome {
    /// A folder of this name that an earlier Host left behind is deleted first.
    pub(crate) fn create(router_root: &Path, harness: &str) -> std::io::Result<Self> {
        let path = router_root.join(format!("capability-home-{harness}"));
        delete(&path)?;
        ensure_private_directory(&path).map_err(std::io::Error::other)?;
        Ok(Self(path))
    }
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

/// `remove_dir_all` removes a link itself and never follows one.
fn delete(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

impl Drop for CapabilityHome {
    fn drop(&mut self) {
        if let Err(error) = delete(&self.0) {
            tracing::warn!(%error, "an empty program home could not be deleted");
        }
    }
}

#[cfg(test)]
#[path = "capability_home_test.rs"]
mod tests;
