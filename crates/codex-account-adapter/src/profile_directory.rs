use crate::CodexAdapterError as Error;
use fs2::FileExt;
use rustix::fs::{Mode, OFlags, open};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, TryLockError},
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

impl ProfileHomeSpec {
    pub fn skills_root(&self) -> PathBuf {
        self.root_dir.join("skills")
    }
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

fn open_lock_file(path: &Path, create: bool) -> Result<File, Error> {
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
    Ok(file)
}

fn probe_host_lock(path: &Path) -> Result<(), Error> {
    let file = open_lock_file(path, false)?;
    match file.try_lock_shared() {
        Ok(()) => Ok(()),
        Err(TryLockError::WouldBlock) => Err(Error::HostLockHeld),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

use switchboard_account_contracts::{ProjectionReport, WorkspaceSkillBundle};
use switchboard_account_machines::drive_workspace_skill_projection;
use switchboard_credential_custody::skill_projection;

impl CodexHomeManager {
    fn projection_root(&self, profile: &AccountProfile) -> Result<PathBuf, AdapterPortError> {
        if profile.harness != AccountHarnessKind::Codex
            || profile.home != ProfileHomeKind::ManagedIsolated
        {
            return Err(AdapterPortError::NotSupported);
        }
        std::path::absolute(self.paths(profile)?.skills_root())
            .map_err(|_| AdapterPortError::Unavailable)
    }

    pub fn apply_workspace_skill_bundle(
        &self,
        profile: &AccountProfile,
        bundle: &WorkspaceSkillBundle,
    ) -> Result<ProjectionReport, AdapterPortError> {
        let root = self.projection_root(profile)?;
        drive_workspace_skill_projection(bundle.revision, &bundle.expected_digest, || {
            skill_projection::apply_to_profile(&root, bundle, || {
                self.prepare_profile_home(profile).map(drop)
            })
        })
    }

    pub fn inspect_workspace_skill_projection(
        &self,
        profile: &AccountProfile,
        revision: u64,
        digest: &str,
    ) -> Result<ProjectionReport, AdapterPortError> {
        let root = self.projection_root(profile)?;
        if !skill_projection::valid_skill_digest(digest) {
            return Err(AdapterPortError::NotSupported);
        }
        drive_workspace_skill_projection(revision, digest, || {
            skill_projection::inspect_workspace_skill_projection(&root, revision, digest)
        })
    }

    /// The Router owns the parent directory and lock. Account commands only create managed homes.
    pub fn for_router_root(root: &Path, default_home: PathBuf) -> Result<Self, Error> {
        reject_parent_traversal(root)?;
        let locks = default_home
            .parent()
            .map(|home| home.join(".codex-router/host.lock"))
            .into_iter()
            .collect();
        Ok(Self::new(root.to_owned(), default_home, locks))
    }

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
        reject_parent_traversal(&self.default_codex_home)?;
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
            spec.skills_root(),
        ] {
            if create {
                ensure_directory(&dir)?;
            } else {
                check_directory_path(&dir)?;
            }
        }
        // Codex owns the subtree (including package symlinks). We only consume auth.json.
        if let Some(meta) = existing(&spec.root_dir.join("auth.json"))?
            && (!meta.is_file() || meta.nlink() != 1)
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

    fn check_existing_state_path(&self, path: &Path) -> Result<(), Error> {
        reject_parent_traversal(path)?;
        if let Ok(relative) = path.strip_prefix(&self.state_root) {
            let mut current = self.state_root.clone();
            if let Some(meta) = existing(&current)? {
                check_directory(&meta)?;
            }
            for part in relative.components() {
                current.push(part);
                if let Some(meta) = existing(&current)? {
                    check_directory(&meta)?;
                }
            }
        } else if let Some(meta) = existing(path)?
            && !meta.is_dir()
        {
            return Err(invalid("redirected lock directory"));
        }
        Ok(())
    }

    pub fn prepare_profile_home(&self, profile: &AccountProfile) -> Result<ProfileHomeSpec, Error> {
        let spec = self.paths(profile)?;
        if profile.home == ProfileHomeKind::ManagedIsolated {
            self.verify_managed_paths(&spec, true)?;
        } else {
            self.check_existing_state_path(&self.state_root.join("s"))?;
            Self::check_socket(&spec.socket_path)?;
        }
        Ok(spec)
    }

    pub fn profile_skill_read_only_roots(
        &self,
        profile: &AccountProfile,
    ) -> Result<Vec<PathBuf>, Error> {
        if profile.home == ProfileHomeKind::DefaultHome {
            return Err(Error::DefaultHomeProtected);
        }
        let home = self.prepare_profile_home(profile)?;
        self.launch_roots(&home)
    }

    pub(crate) fn launch_roots(&self, home: &ProfileHomeSpec) -> Result<Vec<PathBuf>, Error> {
        let root = std::path::absolute(home.skills_root())?;
        let ambient = self
            .default_codex_home
            .parent()
            .map(std::path::absolute)
            .transpose()?;
        skill_projection::resolve_profile_skill_roots(&[root], ambient.as_deref())
            .map_err(|_| invalid("unsafe skill root"))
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
            reject_parent_traversal(path)?;
            if let Some(parent) = path.parent() {
                self.check_existing_state_path(parent)?;
            }
            if existing(path)?.is_some() {
                probe_host_lock(path)?;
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
        let file = open_lock_file(&path, true)?;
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
