//! The only owner of Claude `CLAUDE_CONFIG_DIR` creation, verification and locking.
use crate::ClaudeAdapterError as Error;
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
const CLAUDE: &str = "claude";
const CONFIG: &str = "config";
const PROFILE_LOCK: &str = "profile.lock";
const SKILLS: &str = "skills";
const PLUGINS: &str = "plugins";

/// One prepared profile home. `config_dir` is the profile's `CLAUDE_CONFIG_DIR`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeProfileHome {
    pub profile_id: AccountProfileId,
    pub config_dir: PathBuf,
    pub skill_roots: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct ClaudeHomeManager {
    router_root: PathBuf,
    default_claude_home: PathBuf,
}

pub struct ClaudeDirectoryLockGuard {
    _file: File,
}

fn invalid(reason: &'static str) -> Error {
    Error::InvalidProfileDirectory { reason }
}

fn reject_parent_traversal(path: &Path) -> Result<(), Error> {
    if path.as_os_str().is_empty() || path.components().any(|part| part == Component::ParentDir) {
        return Err(invalid("empty path or parent traversal"));
    }
    Ok(())
}

fn existing(path: &Path) -> Result<Option<Metadata>, Error> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn effective_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

/// Inspect the directory through a no-follow descriptor, so the checked object is the opened one.
fn open_directory(path: &Path) -> Result<Metadata, Error> {
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| invalid("expected a directory that is not a link"))?;
    Ok(File::from(fd).metadata()?)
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
    check_private(&open_directory(path)?)
}

fn overlaps(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

use switchboard_account_contracts::{ProjectionReport, WorkspaceSkillBundle};
use switchboard_account_machines::drive_workspace_skill_projection;
use switchboard_credential_custody::skill_projection;

impl ClaudeHomeManager {
    fn projection_root(&self, profile: &AccountProfile) -> Result<PathBuf, AdapterPortError> {
        if profile.harness != AccountHarnessKind::Claude
            || profile.home != ProfileHomeKind::ManagedIsolated
        {
            return Err(AdapterPortError::NotSupported);
        }
        Ok(self.home_paths(profile)?.config_dir.join(SKILLS))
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

    /// `router_root` is the Router's private state root. Claude homes live under
    /// `<router_root>/accounts/claude/<profile_id>/config`.
    pub fn for_router_root(
        router_root: &Path,
        default_claude_home: PathBuf,
    ) -> Result<Self, Error> {
        reject_parent_traversal(router_root)?;
        reject_parent_traversal(&default_claude_home)?;
        let manager = Self {
            router_root: router_root.to_owned(),
            default_claude_home,
        };
        manager.check_default_overlap()?;
        Ok(manager)
    }

    fn managed_root(&self) -> PathBuf {
        self.router_root.join(ACCOUNTS).join(CLAUDE)
    }

    /// Refuse a managed area that equals, contains or sits inside the default home,
    /// both as configured and after resolving any existing links.
    fn check_default_overlap(&self) -> Result<(), Error> {
        let managed = self.managed_root();
        if overlaps(&managed, &self.default_claude_home) {
            return Err(Error::DefaultHomeProtected);
        }
        let default = fs::canonicalize(&self.default_claude_home).ok();
        let root = fs::canonicalize(&self.router_root).ok();
        if let (Some(default), Some(root)) = (default, root)
            && overlaps(&root.join(ACCOUNTS).join(CLAUDE), &default)
        {
            return Err(Error::DefaultHomeProtected);
        }
        Ok(())
    }

    fn profile_root(&self, profile: &AccountProfile) -> Result<PathBuf, Error> {
        if profile.harness != AccountHarnessKind::Claude {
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
    pub fn home_paths(&self, profile: &AccountProfile) -> Result<ClaudeProfileHome, Error> {
        let config_dir = self.profile_root(profile)?.join(CONFIG);
        Ok(ClaudeProfileHome {
            profile_id: profile.profile_id,
            skill_roots: vec![config_dir.join(SKILLS), config_dir.join(PLUGINS)],
            config_dir,
        })
    }

    fn check_router_root(&self) -> Result<(), Error> {
        let meta = open_directory(&self.router_root)?;
        if meta.uid() != effective_uid() || meta.mode() & 0o022 != 0 {
            return Err(invalid(
                "router root must be owned by this user and not shared",
            ));
        }
        Ok(())
    }

    /// Create or verify every owned directory from `accounts` down to `config`.
    fn prepare_chain(&self, profile: &AccountProfile) -> Result<ClaudeProfileHome, Error> {
        self.check_default_overlap()?;
        let home = self.home_paths(profile)?;
        self.check_router_root()?;
        let accounts = self.router_root.join(ACCOUNTS);
        let managed = self.managed_root();
        let profile_root = self.profile_root(profile)?;
        for dir in [&accounts, &managed, &profile_root, &home.config_dir] {
            ensure_private_directory(dir)?;
        }
        self.check_default_overlap()?;
        Ok(home)
    }

    pub fn prepare_profile_home(
        &self,
        profile: &AccountProfile,
    ) -> Result<ClaudeProfileHome, Error> {
        let mut home = self.prepare_chain(profile)?;
        for root in &home.skill_roots {
            ensure_private_directory(root)?;
        }
        home.skill_roots = skill_projection::resolve_profile_skill_roots(
            &home.skill_roots,
            self.default_claude_home.parent(),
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

    /// The lock sits beside `config`, outside both the Host lock and Claude's own tree.
    pub fn acquire_lock(
        &self,
        profile: &AccountProfile,
    ) -> Result<ClaudeDirectoryLockGuard, Error> {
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
            Ok(()) => Ok(ClaudeDirectoryLockGuard { _file: file }),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Err(Error::DirectoryLockBusy),
            Err(e) => Err(e.into()),
        }
    }
}

impl AccountDirectoryLockPort for ClaudeHomeManager {
    type Guard = ClaudeDirectoryLockGuard;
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
