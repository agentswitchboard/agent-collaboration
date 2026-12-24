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
    AdapterPortError, HarnessAuthMethod,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileHomeSpec {
    pub profile_id: AccountProfileId,
    pub auth_method: HarnessAuthMethod,
    pub root_dir: PathBuf,
    pub socket_path: PathBuf,
}

impl ProfileHomeSpec {
    pub fn skills_root(&self) -> PathBuf {
        self.root_dir.join("skills")
    }

    pub(crate) fn launch_roots(&self, default_codex_home: &Path) -> Result<Vec<PathBuf>, Error> {
        let root = std::path::absolute(self.skills_root())?;
        let ambient = default_codex_home
            .parent()
            .map(std::path::absolute)
            .transpose()?;
        let mut roots = vec![root];
        if let Some(ambient) = ambient {
            let shared = ambient.join(".agents/skills");
            if shared.is_dir() {
                roots.push(shared);
            }
        }
        Ok(roots)
    }
}

#[derive(Clone)]
pub struct CodexHomeManager {
    state_root: PathBuf,
    default_codex_home: PathBuf,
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
    reject_parent_traversal(state_root)?;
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
    check_directory_path(path)
}

fn reject_parent_traversal(path: &Path) -> Result<(), Error> {
    if path.components().any(|part| part == Component::ParentDir) {
        return Err(invalid("parent traversal"));
    }
    Ok(())
}

// Validate the owned components from the outside in. Above the state root,
// platform aliases such as /var and /tmp are part of the configured location.
fn check_directory_path(path: &Path) -> Result<(), Error> {
    check_directory(&fs::symlink_metadata(path)?)
}

pub(crate) fn check_auth_path(path: &Path) -> Result<(), Error> {
    reject_parent_traversal(path)?;
    let Some(home) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(());
    };
    if let Some(profiles) = home.parent().filter(|p| p.ends_with("harness-profiles")) {
        let state_root = profiles
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| invalid("missing state root"))?;
        check_directory_path(state_root)?;
        check_directory_path(profiles)?;
        check_directory_path(home)?;
    } else if !fs::symlink_metadata(home)?.is_dir() {
        return Err(invalid("redirected auth directory"));
    }
    Ok(())
}

fn open_lock_file(path: &Path) -> Result<File, Error> {
    if let Some(meta) = existing(path)?
        && (!meta.is_file() || meta.nlink() != 1)
    {
        return Err(invalid("unsafe lock file"));
    }
    let flags =
        OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDWR | OFlags::NONBLOCK | OFlags::CREATE;
    let file =
        File::from(open(path, flags, Mode::RUSR | Mode::WUSR).map_err(std::io::Error::from)?);
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o7777 != 0o600 {
        return Err(invalid("unsafe lock file"));
    }
    Ok(file)
}

impl CodexHomeManager {
    pub fn for_router_root(root: &Path, default_home: PathBuf) -> Result<Self, Error> {
        reject_parent_traversal(root)?;
        Ok(Self::new(root.to_owned(), default_home))
    }

    pub fn new(state_root: PathBuf, default_codex_home: PathBuf) -> Self {
        Self {
            state_root,
            default_codex_home,
        }
    }

    fn private_root(&self) -> Result<(), Error> {
        reject_parent_traversal(&self.state_root)?;
        reject_parent_traversal(&self.default_codex_home)?;
        if self.state_root.starts_with(&self.default_codex_home) {
            return Err(invalid("state overlaps default home"));
        }
        ensure_directory(&self.state_root)
    }

    fn paths(&self, profile: &AccountProfile) -> Result<ProfileHomeSpec, Error> {
        if profile.harness != AccountHarnessKind::Codex {
            return Err(invalid("wrong harness"));
        }
        if profile.auth_method == HarnessAuthMethod::SetupToken {
            return Err(Error::UnsupportedAuthMethod);
        }
        reject_parent_traversal(&self.default_codex_home)?;
        let profile_id = profile.profile_id;
        let socket_path = socket_path_for(&self.state_root, profile_id)?;
        let root_dir = self
            .state_root
            .join("harness-profiles")
            .join(String::from(profile_id));
        Ok(ProfileHomeSpec {
            profile_id,
            auth_method: profile.auth_method,
            root_dir,
            socket_path,
        })
    }

    fn verify_managed_paths(&self, spec: &ProfileHomeSpec, create: bool) -> Result<(), Error> {
        self.private_root()?;
        for dir in [
            self.state_root.join("harness-profiles"),
            self.state_root.join("s"),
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
                check_directory_path(&dir)?;
            }
        }
        // Codex owns the subtree (including package symlinks). We only consume auth.json.
        if let Some(meta) = existing(&spec.root_dir.join("auth.json"))?
            && (!meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o7777 != 0o600)
        {
            return Err(invalid("unsafe auth file"));
        }
        Self::check_socket(&spec.socket_path)
    }

    fn check_socket(path: &Path) -> Result<(), Error> {
        if let Some(meta) = existing(path)?
            && (!meta.file_type().is_socket() || meta.nlink() != 1)
        {
            return Err(invalid("unsafe socket entry"));
        }
        Ok(())
    }

    /// Keep the same lock through a login ceremony, including profile compilation.
    pub fn prepare_locked_profile_home(
        &self,
        profile: &AccountProfile,
    ) -> Result<(ProfileHomeSpec, DirectoryLockGuard), Error> {
        let home = self.paths(profile)?;
        self.verify_managed_paths(&home, true)?;
        let guard = Self::acquire_lock(&home)?;
        crate::profile_compiler::sync_profile_files(
            &self.state_root,
            &self.default_codex_home,
            &home.root_dir,
        )?;
        Ok((home, guard))
    }

    pub fn sync_profile(&self, profile: &AccountProfile) -> Result<ProfileHomeSpec, Error> {
        self.prepare_locked_profile_home(profile)
            .map(|(home, _guard)| home)
    }

    pub fn prepare_profile_home(&self, profile: &AccountProfile) -> Result<ProfileHomeSpec, Error> {
        self.sync_profile(profile)
    }

    pub fn profile_skill_read_only_roots(
        &self,
        profile: &AccountProfile,
    ) -> Result<Vec<PathBuf>, Error> {
        let home = self.prepare_profile_home(profile)?;
        home.launch_roots(&self.default_codex_home)
    }

    pub(crate) fn default_codex_home(&self) -> &Path {
        &self.default_codex_home
    }

    pub fn remove_profile_home(&self, profile: &AccountProfile) -> Result<(), Error> {
        let spec = self.paths(profile)?;
        self.verify_managed_paths(&spec, false)?;
        let _guard = Self::acquire_lock(&spec)?;
        if existing(&spec.socket_path)?.is_some() {
            fs::remove_file(spec.socket_path)?;
        }
        fs::remove_dir_all(spec.root_dir)?;
        Ok(())
    }

    fn acquire_lock(home: &ProfileHomeSpec) -> Result<DirectoryLockGuard, Error> {
        let file = open_lock_file(&home.root_dir.join("profile.lock"))?;
        match file.try_lock_exclusive() {
            Ok(()) => Ok(DirectoryLockGuard { _file: file }),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Err(Error::DirectoryLockBusy),
            Err(e) => Err(e.into()),
        }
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
        let home = self.paths(profile)?;
        tokio::task::spawn_blocking(move || {
            homes.verify_managed_paths(&home, true)?;
            Self::acquire_lock(&home)
        })
        .await
        .map_err(|_| AdapterPortError::Unavailable)?
        .map_err(Into::into)
    }
}

#[cfg(test)]
#[path = "profile_directory_test.rs"]
mod tests;
