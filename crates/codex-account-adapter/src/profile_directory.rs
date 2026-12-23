use crate::CodexAdapterError as Error;
use fs2::FileExt;
use rustix::fs::{Mode, OFlags, open};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt},
    path::{Component, Path, PathBuf},
};
use switchboard_account_contracts::{
    AccountDirectoryLockPort, AccountHarnessKind, AccountProfile, AccountProfileId,
    AdapterPortError, ProfileHomeKind,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileHomeSpec {
    pub profile_id: AccountProfileId,
    pub kind: ProfileHomeKind,
    pub root_dir: PathBuf,
    pub socket_path: PathBuf,
}

#[derive(Clone)]
pub struct CodexHomeManager {
    state_root: PathBuf,
    default_codex_home: PathBuf,
    host_lock_paths: Vec<PathBuf>,
}

pub struct DirectoryLockGuard {
    _file: File,
}

fn short_name(id: AccountProfileId) -> String {
    Sha256::digest(String::from(id).as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn socket_path_for(state_root: &Path, profile_id: AccountProfileId) -> Result<PathBuf, Error> {
    let path = state_root
        .join("s")
        .join(format!("{}.sock", short_name(profile_id)));
    let length = path.as_os_str().len();
    if length > 103 {
        return Err(Error::SocketPathTooLong { length, limit: 103 });
    }
    Ok(path)
}

fn invalid(reason: &'static str) -> Error {
    Error::InvalidProfileDirectory { reason }
}

fn existing(path: &Path) -> Result<Option<Metadata>, Error> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn check_directory(meta: &Metadata) -> Result<(), Error> {
    if !meta.is_dir() || meta.mode() & 0o7777 != 0o700 {
        return Err(invalid("expected private 0700 directory"));
    }
    Ok(())
}

fn ensure_directory(path: &Path) -> Result<(), Error> {
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(path)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    check_directory(&fs::symlink_metadata(path)?)
}

pub(crate) fn check_ancestors(path: &Path) -> Result<(), Error> {
    let mut prefix = PathBuf::new();
    for component in path.components() {
        if component == Component::ParentDir {
            return Err(invalid("parent traversal"));
        }
        prefix.push(component);
        if let Some(meta) = existing(&prefix)?
            && !meta.is_dir()
        {
            return Err(invalid("redirected directory"));
        }
    }
    Ok(())
}

fn verify_tree(root: &Path) -> Result<(), Error> {
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        check_directory(&fs::symlink_metadata(&dir)?)?;
        for child in fs::read_dir(dir)? {
            let child = child?;
            let meta = child.metadata()?;
            if meta.is_dir() {
                pending.push(child.path());
            } else if !meta.is_file() || meta.nlink() != 1 {
                return Err(invalid("linked or special entry"));
            }
        }
    }
    Ok(())
}

fn lock_file(path: &Path, create: bool, busy: Error) -> Result<File, Error> {
    if let Some(meta) = existing(path)?
        && (!meta.is_file() || meta.nlink() != 1)
    {
        return Err(invalid("unsafe lock file"));
    }
    let mut flags = OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDWR | OFlags::NONBLOCK;
    if create {
        flags |= OFlags::CREATE;
    }
    let file =
        File::from(open(path, flags, Mode::RUSR | Mode::WUSR).map_err(std::io::Error::from)?);
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || (create && meta.mode() & 0o7777 != 0o600) {
        return Err(invalid("unsafe lock file"));
    }
    match file.try_lock_exclusive() {
        Ok(()) => Ok(file),
        Err(e) if e.kind() == ErrorKind::WouldBlock => Err(busy),
        Err(e) => Err(e.into()),
    }
}

impl CodexHomeManager {
    pub fn new(
        state_root: PathBuf,
        default_codex_home: PathBuf,
        mut host_lock_paths: Vec<PathBuf>,
    ) -> Self {
        host_lock_paths.push(state_root.join("host.lock"));
        Self {
            state_root,
            default_codex_home,
            host_lock_paths,
        }
    }

    fn private_root(&self) -> Result<(), Error> {
        check_ancestors(&self.state_root)?;
        if self.state_root.starts_with(&self.default_codex_home) {
            return Err(invalid("state overlaps default home"));
        }
        ensure_directory(&self.state_root)
    }

    fn paths(&self, profile: &AccountProfile) -> Result<ProfileHomeSpec, Error> {
        if profile.harness != AccountHarnessKind::Codex {
            return Err(invalid("wrong harness"));
        }
        let profile_id = profile.profile_id;
        let socket_path = socket_path_for(&self.state_root, profile_id)?;
        let root_dir = match profile.home {
            ProfileHomeKind::DefaultHome => self.default_codex_home.clone(),
            ProfileHomeKind::ManagedIsolated => self
                .state_root
                .join("harness-profiles")
                .join(String::from(profile_id)),
        };
        Ok(ProfileHomeSpec {
            profile_id,
            kind: profile.home,
            root_dir,
            socket_path,
        })
    }

    fn verify_managed_paths(&self, spec: &ProfileHomeSpec, create: bool) -> Result<(), Error> {
        self.private_root()?;
        for dir in [
            self.state_root.join("harness-profiles"),
            self.state_root.join("s"),
            self.state_root.join("locks"),
        ] {
            if self.default_codex_home.starts_with(&dir) {
                return Err(invalid("managed area overlaps default home"));
            }
        }
        for dir in [
            self.state_root.join("harness-profiles"),
            self.state_root.join("s"),
            spec.root_dir.clone(),
        ] {
            if create {
                ensure_directory(&dir)?;
            } else {
                check_directory(&fs::symlink_metadata(&dir)?)?;
            }
        }
        verify_tree(&spec.root_dir)?;
        if let Some(meta) = existing(&spec.socket_path)?
            && (!meta.file_type().is_socket() || meta.nlink() != 1)
        {
            return Err(invalid("unsafe socket entry"));
        }
        Ok(())
    }

    pub fn prepare_profile_home(&self, profile: &AccountProfile) -> Result<ProfileHomeSpec, Error> {
        let spec = self.paths(profile)?;
        if profile.home == ProfileHomeKind::ManagedIsolated {
            self.verify_managed_paths(&spec, true)?;
        }
        Ok(spec)
    }

    pub fn remove_profile_home(&self, profile: &AccountProfile) -> Result<(), Error> {
        if profile.home == ProfileHomeKind::DefaultHome {
            return Err(Error::DefaultHomeRemovalForbidden);
        }
        let spec = self.paths(profile)?;
        let _guard = self.acquire_lock(profile.profile_id)?;
        self.verify_managed_paths(&spec, false)?;
        if existing(&spec.socket_path)?.is_some() {
            fs::remove_file(spec.socket_path)?;
        }
        fs::remove_dir_all(spec.root_dir)?;
        Ok(())
    }

    pub fn authorize_default_home_mutation(&self, confirm_default_home: bool) -> Result<(), Error> {
        if !confirm_default_home {
            return Err(Error::DefaultHomeConfirmationRequired);
        }
        for path in &self.host_lock_paths {
            if let Some(parent) = path.parent() {
                check_ancestors(parent)?;
            }
            if existing(path)?.is_some() {
                drop(lock_file(path, false, Error::HostLockHeld)?);
            }
        }
        Ok(())
    }

    fn acquire_lock(&self, id: AccountProfileId) -> Result<DirectoryLockGuard, Error> {
        self.private_root()?;
        let locks = self.state_root.join("locks");
        if self.default_codex_home.starts_with(&locks) {
            return Err(invalid("lock overlaps default home"));
        }
        ensure_directory(&locks)?;
        let path = locks.join(format!("{}.lock", short_name(id)));
        Ok(DirectoryLockGuard {
            _file: lock_file(&path, true, Error::DirectoryLockBusy)?,
        })
    }
}

impl AccountDirectoryLockPort for CodexHomeManager {
    type Guard = DirectoryLockGuard;
    async fn lock_directory(
        &self,
        profile: &AccountProfile,
    ) -> Result<Self::Guard, AdapterPortError> {
        if profile.harness != AccountHarnessKind::Codex {
            return Err(AdapterPortError::NotSupported);
        }
        let homes = self.clone();
        let id = profile.profile_id;
        tokio::task::spawn_blocking(move || homes.acquire_lock(id))
            .await
            .map_err(|_| AdapterPortError::Unavailable)?
            .map_err(Into::into)
    }
}

#[cfg(test)]
#[path = "profile_directory_test.rs"]
mod tests;
