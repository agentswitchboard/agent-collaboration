use crate::GrokAdapterError as Error;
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
pub struct GrokProfileHome {
    pub(crate) profile_id: AccountProfileId,
    root: PathBuf,
    socket: PathBuf,
}
impl GrokProfileHome {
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
    pub fn leader_socket(&self) -> PathBuf {
        self.socket.clone()
    }
}
pub struct GrokProfileHomeManager {
    root: PathBuf,
}
impl GrokProfileHomeManager {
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
            || root.starts_with(ambient.join(".grok"))
            || ambient.starts_with(root.join("harness-profiles"))
        {
            return Err(Error::UnsafeDirectory);
        }
        Ok(Self { root: canonical })
    }
    fn open_home(&self, p: &AccountProfile) -> Result<(GrokProfileHome, File), Error> {
        if p.harness != AccountHarnessKind::GrokBuild || p.home != ProfileHomeKind::ManagedIsolated
        {
            return Err(Error::OutsideScope);
        }
        let id = String::from(p.profile_id);
        let root = self.root.join("harness-profiles/grok").join(&id);
        let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA512, id.as_bytes());
        let prefix = digest
            .as_ref()
            .first_chunk::<8>()
            .ok_or(Error::UnsafeDirectory)?;
        let name = format!("g-{:016x}.sock", u64::from_be_bytes(*prefix));
        let socket = self.root.join("s").join(&name);
        if socket.as_os_str().len() + ".daemon".len() > 103 {
            return Err(Error::SocketPathTooLong);
        }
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
        let sockets = ensure_private_child(&base, "s").map_err(|_| Error::UnsafeDirectory)?;
        let mut parent = base;
        for name in ["harness-profiles", "grok", &id] {
            parent = ensure_private_child(&parent, name).map_err(|_| Error::UnsafeDirectory)?;
        }
        for name in ["xdg-config", "xdg-data"] {
            ensure_private_child(&parent, name).map_err(|_| Error::UnsafeDirectory)?;
        }
        for name in [name.as_str(), &format!("{name}.daemon")] {
            match fs::statat(&sockets, name, fs::AtFlags::SYMLINK_NOFOLLOW) {
                Err(rustix::io::Errno::NOENT) => {}
                Ok(meta)
                    if fs::FileType::from_raw_mode(meta.st_mode) == fs::FileType::Socket
                        && meta.st_uid == metadata.uid() => {}
                _ => return Err(Error::UnsafeDirectory),
            }
        }

        Ok((
            GrokProfileHome {
                root,
                socket,
                profile_id: p.profile_id,
            },
            parent,
        ))
    }
    pub fn prepare_profile_home(&self, p: &AccountProfile) -> Result<GrokProfileHome, Error> {
        self.open_home(p).map(|(home, _)| home)
    }
    pub(crate) fn lock_home(&self, p: &AccountProfile) -> Result<(GrokProfileHome, File), Error> {
        let (home, dir) = self.open_home(p)?;
        fs::flock(&dir, fs::FlockOperation::NonBlockingLockExclusive).map_err(|_| Error::Locked)?;
        Ok((home, dir))
    }
}
impl AccountDirectoryLockPort for GrokProfileHomeManager {
    type Guard = File;
    async fn lock_directory(&self, p: &AccountProfile) -> Result<File, AdapterPortError> {
        Ok(self.lock_home(p)?.1)
    }
}

#[cfg(test)]
#[path = "profile_directory_test.rs"]
mod tests;
