//! The only owner of Claude `CLAUDE_CONFIG_DIR` creation, verification and locking.
use crate::{ClaudeAdapterError as Error, profile_compiler::sync_personal_files};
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
    AdapterPortError,
};
use switchboard_workspace_extensions::skill_projection::{ProfileSync, project_workspaces};
use unicode_normalization::UnicodeNormalization;
use workspace_ids::WorkspaceId;

const ACCOUNTS: &str = "accounts";
const CLAUDE: &str = "claude";
const CONFIG: &str = "config";
const UNSAVED: &str = "sign-in-unsaved";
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
    pub(crate) locks: switchboard_account_profile_lock::ProfileLocks,
    router_root: PathBuf,
    default_claude_home: PathBuf,
}

pub struct ClaudeDirectoryLockGuard {
    _file: File,
}

impl ClaudeDirectoryLockGuard {
    pub(crate) fn into_save_guard(
        self,
        queue: tokio::sync::OwnedMutexGuard<()>,
    ) -> switchboard_account_profile_lock::ProfileSaveGuard {
        switchboard_account_profile_lock::ProfileSaveGuard::new(self._file, queue)
    }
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

/// A missing file is normal for Keychain login. Never modify Claude's own login.
fn check_login_file(config_dir: &Path) -> Result<(), Error> {
    let path = config_dir.join(".credentials.json");
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let fd = match open(&path, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return Ok(()),
        Err(_) => return Err(invalid("unsafe Claude credentials file")),
    };
    let meta = File::from(fd).metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.mode() & 0o7777 != 0o600
        || meta.uid() != effective_uid()
    {
        return Err(invalid("unsafe Claude credentials file"));
    }
    Ok(())
}

fn overlaps(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

impl ClaudeHomeManager {
    /// Claude attaches one locally synced plugin per session, outside the shared profile.
    pub fn workspace_plugin_paths(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Vec<PathBuf>, Error> {
        switchboard_workspace_extensions::skill_projection::workspace_plugin_paths(
            &self.router_root,
            workspace_id,
        )
        .map_err(|_| invalid("cannot resolve local Claude workspace plugin"))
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
            // Claude derives its Keychain account from this path. Use one spelling
            // for directory creation, CLI probes and worker launches.
            router_root: PathBuf::from(
                router_root
                    .to_str()
                    .ok_or_else(|| invalid("router root is not UTF-8"))?
                    .nfc()
                    .collect::<String>(),
            ),
            locks: Default::default(),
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
        Ok(self.managed_root().join(String::from(profile.profile_id)))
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
        check_login_file(&home.config_dir)?;
        Ok(home)
    }

    pub fn prepare_profile_home(
        &self,
        profile: &AccountProfile,
    ) -> Result<ClaudeProfileHome, Error> {
        Ok(self.sync_profile(profile)?.home)
    }

    /// Explicit sync and automatic worker preparation share one locked update.
    pub fn sync_profile(
        &self,
        profile: &AccountProfile,
    ) -> Result<ProfileSync<ClaudeProfileHome>, Error> {
        let _lock = self.acquire_lock(profile)?;
        let mut home = self.home_paths(profile)?;
        sync_personal_files(&self.default_claude_home, &home.config_dir)?;
        if let Some(user_home) = self.default_claude_home.parent() {
            let shared = user_home.join(".agents/skills");
            if shared.is_dir() {
                home.skill_roots.push(shared);
            }
        }
        let workspaces = project_workspaces(&self.router_root, |entry| {
            Ok(switchboard_account_contracts::ProjectionReport {
                revision: entry.bundle.revision,
                observed_digest: Some(entry.bundle.expected_digest),
                state: switchboard_account_contracts::ProjectionState::Projected,
            })
        })
        .map_err(|_| Error::DoorUnavailable)?;
        Ok(ProfileSync { home, workspaces })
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
        self.lock_root(&self.profile_root(profile)?)
    }

    fn marker_directory(&self, id: AccountProfileId) -> Result<File, Error> {
        self.check_default_overlap()?;
        self.check_router_root()?;
        let mut dir = File::from(
            open(
                &self.router_root,
                OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY,
                Mode::empty(),
            )
            .map_err(|_| invalid("unsafe Router root"))?,
        );
        let name = String::from(id);
        for child in [ACCOUNTS, CLAUDE, name.as_str()] {
            dir = File::from(
                rustix::fs::openat(
                    &dir,
                    child,
                    OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY,
                    Mode::empty(),
                )
                .map_err(|_| invalid("unsafe profile directory"))?,
            );
            check_private(&dir.metadata()?)?;
        }
        Ok(dir)
    }

    /// Create the evidence before launching a new login. Never replace an existing entry.
    pub fn mark_unsaved_sign_in(&self, profile: &AccountProfile) -> Result<(), Error> {
        self.prepare_chain(profile)?;
        let dir = self.marker_directory(profile.profile_id)?;
        let marker = File::from(
            rustix::fs::openat(
                &dir,
                UNSAVED,
                OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(|_| invalid("cannot create sign-in marker"))?,
        );
        marker.sync_all()?;
        dir.sync_all()?;
        Ok(())
    }

    fn has_marker(dir: &File) -> Result<bool, Error> {
        let stat = match rustix::fs::statat(dir, UNSAVED, rustix::fs::AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(rustix::io::Errno::NOENT) => return Ok(false),
            Err(_) => return Err(invalid("cannot inspect sign-in marker")),
        };
        Ok(
            rustix::fs::FileType::from_raw_mode(stat.st_mode) == rustix::fs::FileType::RegularFile
                && stat.st_mode & 0o7777 == 0o600
                && stat.st_nlink == 1
                && stat.st_size == 0
                && stat.st_uid == effective_uid(),
        )
    }

    pub fn clear_unsaved_sign_in(&self, id: AccountProfileId) -> Result<(), Error> {
        let dir = self.marker_directory(id)?;
        if !Self::has_marker(&dir)? {
            return Err(invalid("sign-in marker missing or invalid"));
        }
        rustix::fs::unlinkat(&dir, UNSAVED, rustix::fs::AtFlags::empty())
            .map_err(|_| invalid("cannot clear sign-in marker"))?;
        dir.sync_all()?;
        Ok(())
    }

    pub(crate) fn recovery_candidates(&self) -> Result<Vec<AccountProfileId>, Error> {
        self.check_default_overlap()?;
        self.check_router_root()?;
        for path in [self.router_root.join(ACCOUNTS), self.managed_root()] {
            if existing(&path)?.is_none() {
                return Ok(Vec::new());
            }
            check_private(&open_directory(&path)?)?;
        }
        let mut ids = Vec::new();
        for item in fs::read_dir(self.managed_root())? {
            let entry = item?;
            if entry.file_type()?.is_dir()
                && let Ok(name) = entry.file_name().into_string()
                && let Ok(id) = AccountProfileId::try_from(name)
                && Self::has_marker(&self.marker_directory(id)?)?
            {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    pub(crate) fn recover_home(
        &self,
        id: AccountProfileId,
    ) -> Result<(ClaudeProfileHome, ClaudeDirectoryLockGuard), Error> {
        let root = self.managed_root().join(String::from(id));
        let config_dir = root.join(CONFIG);
        for path in [&root, &config_dir] {
            check_private(&open_directory(path)?)?;
        }
        check_login_file(&config_dir)?;
        let lock = self.lock_root(&root)?;
        if !Self::has_marker(&self.marker_directory(id)?)? {
            return Err(invalid("sign-in marker no longer present"));
        }
        Ok((
            ClaudeProfileHome {
                profile_id: id,
                config_dir,
                skill_roots: Vec::new(),
            },
            lock,
        ))
    }

    pub(crate) fn remove_recovered_home(
        &self,
        home: &ClaudeProfileHome,
        _guard: &ClaudeDirectoryLockGuard,
    ) -> Result<(), Error> {
        let root = self.managed_root().join(String::from(home.profile_id));
        check_private(&open_directory(&root)?)?;
        fs::remove_dir_all(root)?;
        Ok(())
    }

    fn lock_root(&self, root: &Path) -> Result<ClaudeDirectoryLockGuard, Error> {
        let path = root.join(PROFILE_LOCK);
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
    pub(crate) fn remove_profile_home(
        &self,
        profile: &AccountProfile,
        _guard: &ClaudeDirectoryLockGuard,
    ) -> Result<(), Error> {
        self.prepare_chain(profile)?;
        fs::remove_dir_all(self.profile_root(profile)?)?;
        Ok(())
    }
    pub async fn sync_profile_with_retry(
        &self,
        profile: &AccountProfile,
        end: switchboard_account_contracts::WaitEnd,
        clock: &dyn router_clock::RuntimeClock,
    ) -> Result<
        switchboard_workspace_extensions::skill_projection::ProfileSync<ClaudeProfileHome>,
        Error,
    > {
        self.locks
            .acquire(
                profile,
                end,
                || async {
                    let homes = self.clone();
                    let request = profile.clone();
                    tokio::task::spawn_blocking(move || homes.sync_profile(&request))
                        .await
                        .map_err(|_| Error::DoorUnavailable)?
                },
                |error| matches!(error, Error::DirectoryLockBusy),
                |delay| clock.sleep_for(delay),
            )
            .await
            .map(|(result, _guard)| result)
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
