use crate::CursorAdapterError as Error;
use rustix::fs::{self, Mode, OFlags};
use std::{
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};
use switchboard_account_contracts::{
    AccountDirectoryLockPort, AccountHarnessKind, AccountProfile, AccountProfileId,
    AdapterPortError, ProfileHomeKind,
};
use switchboard_credential_custody::ensure_private_child;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CursorProfileHome {
    pub(crate) profile_id: AccountProfileId,
    root: PathBuf,
}
impl CursorProfileHome {
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn profile_id(&self) -> AccountProfileId {
        self.profile_id
    }
    pub fn xdg_config(&self) -> PathBuf {
        self.root.join("xdg-config")
    }
    pub fn xdg_data(&self) -> PathBuf {
        self.root.join("xdg-data")
    }
    pub fn plugin_dir(&self) -> PathBuf {
        self.root.join("plugins")
    }
}
pub struct CursorProfileHomeManager {
    root: PathBuf,
}
impl CursorProfileHomeManager {
    pub(crate) fn router_root(&self) -> &Path {
        &self.root
    }

    pub fn new(root: &Path, ambient: &Path) -> Result<Self, Error> {
        if !root.is_absolute()
            || !ambient.is_absolute()
            || root
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(Error::UnsafeDirectory);
        }
        let canonical = root.canonicalize().map_err(|_| Error::UnsafeDirectory)?;
        let ambient = ambient.canonicalize().map_err(|_| Error::UnsafeDirectory)?;
        if canonical != root
            || ambient.starts_with(root)
            || root.starts_with(ambient.join(".cursor"))
            || ambient.starts_with(root.join("harness-profiles"))
        {
            return Err(Error::UnsafeDirectory);
        }
        Ok(Self { root: canonical })
    }
    fn open_home(&self, p: &AccountProfile) -> Result<(CursorProfileHome, File), Error> {
        if p.harness != AccountHarnessKind::Cursor || p.home != ProfileHomeKind::ManagedIsolated {
            return Err(Error::OutsideScope);
        }
        let id = String::from(p.profile_id);
        let root = self.root.join("harness-profiles/cursor").join(&id);

        let base = File::from(
            fs::open(
                &self.root,
                OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::RDONLY | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| Error::UnsafeDirectory)?,
        );
        let metadata = base.metadata().map_err(|_| Error::UnsafeDirectory)?;
        if metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.mode() & 0o022 != 0
            || self
                .root
                .canonicalize()
                .map_err(|_| Error::UnsafeDirectory)?
                != self.root
        {
            return Err(Error::UnsafeDirectory);
        }
        let mut parent = base;
        for name in ["harness-profiles", "cursor", &id] {
            parent = ensure_private_child(&parent, name).map_err(|_| Error::UnsafeDirectory)?;
        }
        for name in ["xdg-config", "xdg-data", "plugins"] {
            ensure_private_child(&parent, name).map_err(|_| Error::UnsafeDirectory)?;
        }

        Ok((
            CursorProfileHome {
                root,
                profile_id: p.profile_id,
            },
            parent,
        ))
    }
    pub fn prepare_profile_home(&self, p: &AccountProfile) -> Result<CursorProfileHome, Error> {
        self.open_home(p).map(|(home, _)| home)
    }
    pub(crate) fn lock_home(&self, p: &AccountProfile) -> Result<(CursorProfileHome, File), Error> {
        let (home, dir) = self.open_home(p)?;
        fs::flock(&dir, fs::FlockOperation::NonBlockingLockExclusive).map_err(|_| Error::Locked)?;
        Ok((home, dir))
    }
}

#[cfg(test)]
#[path = "profile_directory_test.rs"]
mod tests;
impl AccountDirectoryLockPort for CursorProfileHomeManager {
    type Guard = File;
    async fn lock_directory(&self, p: &AccountProfile) -> Result<File, AdapterPortError> {
        Ok(self.lock_home(p)?.1)
    }
}
