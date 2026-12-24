//! The only owner of managed Antigravity `HOME` creation, verification and locking.
use crate::AntigravityAdapterError as Error;
use fs2::FileExt;
use rustix::fs::{Mode, OFlags, open};
use std::{
    fs::{self, File, Metadata},
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Component, Path, PathBuf},
};
use switchboard_account_contracts::{
    AccountDirectoryLockPort, AccountHarnessKind, AccountProfile, AccountProfileId,
    AdapterPortError, ProfileHomeKind,
};

const ACCOUNTS: &str = "accounts";
const ANTIGRAVITY: &str = "antigravity";
const HOME: &str = "home";
const GEMINI: &str = ".gemini";
const APP_DATA: &str = "antigravity-cli";
const PROFILE_LOCK: &str = "profile.lock";
const SKILLS: &str = "skills";
const PLUGINS: &str = "plugins";

/// One prepared profile. `home` is the child's `HOME`; `app_data_dir` is where the
/// official CLI keeps its login, settings and caches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityProfileHome {
    pub profile_id: AccountProfileId,
    pub home: PathBuf,
    pub gemini_dir: PathBuf,
    pub app_data_dir: PathBuf,
    pub skill_roots: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct AntigravityHomeManager {
    router_root: PathBuf,
    default_gemini_dir: PathBuf,
}

pub struct AntigravityDirectoryLockGuard {
    _file: File,
}

fn invalid(reason: &'static str) -> Error {
    Error::InvalidProfileDirectory { reason }
}

fn reject_relative_or_traversal(path: &Path) -> Result<(), Error> {
    if !path.is_absolute()
        || path.to_str().is_none()
        || path.components().any(|part| part == Component::ParentDir)
    {
        return Err(invalid("expected an absolute UTF-8 path without traversal"));
    }
    Ok(())
}

pub(crate) fn existing(path: &Path) -> Result<Option<Metadata>, Error> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn effective_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

/// Inspect the directory through a no-follow descriptor, so the checked object is the opened one.
pub(crate) fn open_directory(path: &Path) -> Result<File, Error> {
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| invalid("expected a directory that is not a link"))?;
    Ok(File::from(fd))
}

fn check_private(meta: &Metadata) -> Result<(), Error> {
    if !meta.is_dir() || meta.mode() & 0o7777 != 0o700 || meta.uid() != effective_uid() {
        return Err(invalid(
            "expected a private 0700 directory owned by this user",
        ));
    }
    Ok(())
}

fn ensure_private_directory(path: &Path) -> Result<(), Error> {
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(path)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    check_private(&open_directory(path)?.metadata()?)
}

fn overlaps(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

fn normalized_absolute(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path.to_str().is_none() {
        return None;
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component);
            }
        }
    }
    Some(normalized)
}

/// The relative path from `from_dir` to `to_dir`, as `agy` resolves `--app-data-dir`
/// against `--gemini-dir`. Neither directory has to exist.
pub fn relative_path_between(from_dir: &Path, to_dir: &Path) -> Result<String, Error> {
    let not_relative = || invalid("no relative path between the Gemini and data directories");
    let from = normalized_absolute(from_dir).ok_or_else(not_relative)?;
    let to = normalized_absolute(to_dir).ok_or_else(not_relative)?;
    let common = from
        .components()
        .zip(to.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut relative = PathBuf::new();
    for _ in from.components().skip(common) {
        relative.push("..");
    }
    relative.extend(to.components().skip(common));
    if relative.as_os_str().is_empty() || relative.is_absolute() {
        return Err(not_relative());
    }
    relative
        .into_os_string()
        .into_string()
        .map_err(|_| not_relative())
}

use switchboard_account_contracts::{ProjectionReport, WorkspaceSkillBundle};
use switchboard_account_machines::drive_workspace_skill_projection;
use switchboard_credential_custody::skill_projection;

impl AntigravityHomeManager {
    fn projection_root(&self, profile: &AccountProfile) -> Result<PathBuf, AdapterPortError> {
        if profile.harness != AccountHarnessKind::Antigravity
            || profile.home != ProfileHomeKind::ManagedIsolated
        {
            return Err(AdapterPortError::NotSupported);
        }
        Ok(self.home_paths(profile)?.app_data_dir.join(SKILLS))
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

    /// `router_root` is the Router's private state root. Managed homes live under
    /// `<router_root>/accounts/antigravity/<profile_id>/home`. `default_gemini_dir` is
    /// the person's own `~/.gemini`: it is passed to `agy` as `--gemini-dir` and is
    /// never created, written or overlapped.
    pub fn for_router_root(router_root: &Path, default_gemini_dir: PathBuf) -> Result<Self, Error> {
        reject_relative_or_traversal(router_root)?;
        reject_relative_or_traversal(&default_gemini_dir)?;
        let manager = Self {
            router_root: router_root.to_owned(),
            default_gemini_dir,
        };
        manager.check_default_overlap()?;
        Ok(manager)
    }

    pub fn host_gemini_dir(&self) -> &Path {
        &self.default_gemini_dir
    }

    fn managed_root(&self) -> PathBuf {
        self.router_root.join(ACCOUNTS).join(ANTIGRAVITY)
    }

    /// Refuse a managed area that equals, contains or sits inside the default Gemini
    /// directory, both as configured and after resolving any existing links.
    fn check_default_overlap(&self) -> Result<(), Error> {
        let managed = self.managed_root();
        if overlaps(&managed, &self.default_gemini_dir) {
            return Err(Error::DefaultHomeProtected);
        }
        let default = fs::canonicalize(&self.default_gemini_dir).ok();
        let root = fs::canonicalize(&self.router_root).ok();
        if let (Some(default), Some(root)) = (default, root)
            && overlaps(&root.join(ACCOUNTS).join(ANTIGRAVITY), &default)
        {
            return Err(Error::DefaultHomeProtected);
        }
        Ok(())
    }

    pub(crate) fn profile_root(&self, profile: &AccountProfile) -> Result<PathBuf, Error> {
        if profile.harness != AccountHarnessKind::Antigravity {
            return Err(Error::WrongHarness);
        }
        match profile.home {
            ProfileHomeKind::DefaultHome => Err(Error::DefaultHomeProtected),
            ProfileHomeKind::ManagedIsolated => {
                Ok(self.managed_root().join(String::from(profile.profile_id)))
            }
        }
    }

    /// The paths a profile uses. Nothing is created or checked on disk.
    pub fn home_paths(&self, profile: &AccountProfile) -> Result<AntigravityProfileHome, Error> {
        let home = self.profile_root(profile)?.join(HOME);
        let gemini_dir = home.join(GEMINI);
        let app_data_dir = gemini_dir.join(APP_DATA);
        Ok(AntigravityProfileHome {
            profile_id: profile.profile_id,
            skill_roots: vec![app_data_dir.join(SKILLS), app_data_dir.join(PLUGINS)],
            home,
            gemini_dir,
            app_data_dir,
        })
    }

    /// The `--app-data-dir` argument: the profile's data directory relative to `--gemini-dir`.
    pub fn app_data_dir_relative(&self, home: &AntigravityProfileHome) -> Result<String, Error> {
        relative_path_between(&self.default_gemini_dir, &home.app_data_dir)
    }

    pub(crate) fn binding_directory(&self, id: AccountProfileId) -> Result<File, Error> {
        self.check_router_root()?;
        let mut path = self.router_root.clone();
        for part in ["harness-principal-bindings", ANTIGRAVITY, &String::from(id)] {
            path.push(part);
            ensure_private_directory(&path)?;
        }
        let directory = open_directory(&path)?;
        check_private(&directory.metadata()?)?;
        Ok(directory)
    }

    fn check_router_root(&self) -> Result<(), Error> {
        let meta = open_directory(&self.router_root)?.metadata()?;
        if meta.uid() != effective_uid() || meta.mode() & 0o022 != 0 {
            return Err(invalid(
                "router root must be owned by this user and not shared",
            ));
        }
        Ok(())
    }

    /// Create or verify every owned directory from `accounts` down to `antigravity-cli`.
    fn prepare_chain(&self, profile: &AccountProfile) -> Result<AntigravityProfileHome, Error> {
        self.check_default_overlap()?;
        let home = self.home_paths(profile)?;
        self.check_router_root()?;
        let accounts = self.router_root.join(ACCOUNTS);
        let managed = self.managed_root();
        let profile_root = self.profile_root(profile)?;
        for dir in [
            &accounts,
            &managed,
            &profile_root,
            &home.home,
            &home.gemini_dir,
            &home.app_data_dir,
        ] {
            ensure_private_directory(dir)?;
        }
        self.check_default_overlap()?;
        Ok(home)
    }

    pub fn prepare_profile_home(
        &self,
        profile: &AccountProfile,
    ) -> Result<AntigravityProfileHome, Error> {
        let mut home = self.prepare_chain(profile)?;
        for root in &home.skill_roots {
            ensure_private_directory(root)?;
        }
        home.skill_roots = skill_projection::resolve_profile_skill_roots(
            &home.skill_roots,
            self.default_gemini_dir.parent(),
        )
        .map_err(|_| invalid("unsafe skill root"))?;
        Ok(home)
    }

    /// List the profile's skill and plugin roots plus the optional ambient skills path.
    pub fn profile_skill_read_only_roots(
        &self,
        profile: &AccountProfile,
    ) -> Result<Vec<PathBuf>, Error> {
        Ok(self.prepare_profile_home(profile)?.skill_roots)
    }

    /// The lock sits beside `home`, outside both the Host lock and the CLI's own tree.
    pub fn acquire_lock(
        &self,
        profile: &AccountProfile,
    ) -> Result<AntigravityDirectoryLockGuard, Error> {
        self.prepare_chain(profile)?;
        let path = self.profile_root(profile)?.join(PROFILE_LOCK);
        if let Some(meta) = existing(&path)?
            && (!meta.is_file() || meta.nlink() != 1)
        {
            return Err(invalid("unsafe profile lock"));
        }
        let flags =
            OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDWR | OFlags::NONBLOCK | OFlags::CREATE;
        let fd = open(&path, flags, Mode::RUSR | Mode::WUSR)
            .map_err(|_| invalid("unsafe profile lock"))?;
        let file = File::from(fd);
        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.mode() & 0o7777 != 0o600
            || meta.uid() != effective_uid()
        {
            return Err(invalid("unsafe profile lock"));
        }
        match file.try_lock_exclusive() {
            Ok(()) => Ok(AntigravityDirectoryLockGuard { _file: file }),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Err(Error::DirectoryLockBusy),
            Err(e) => Err(e.into()),
        }
    }
}

impl AccountDirectoryLockPort for AntigravityHomeManager {
    type Guard = AntigravityDirectoryLockGuard;
    async fn lock_directory(
        &self,
        profile: &AccountProfile,
    ) -> Result<Self::Guard, AdapterPortError> {
        let homes = self.clone();
        let profile = profile.clone();
        tokio::task::spawn_blocking(move || homes.acquire_lock(&profile))
            .await
            .map_err(|_| AdapterPortError::Unavailable)?
            .map_err(Into::into)
    }
}

#[cfg(test)]
#[path = "profile_directory_test.rs"]
mod tests;
