//! The only owner of Claude `CLAUDE_CONFIG_DIR` creation, verification and locking.
use crate::{ClaudeAdapterError as Error, profile_compiler::sync_personal_files};
use rustix::fs::{Mode, OFlags};
use std::{
    fs::{self, File},
    path::{Component, Path, PathBuf},
};
use switchboard_account_contracts::{
    AccountDirectoryLockPort, AccountHarnessKind, AccountProfile, AccountProfileId,
    AdapterPortError,
};
use switchboard_account_profile_lock::{ProfileLockFileError, try_lock_profile_folder};
use switchboard_credential_custody::{
    CustodyError, MissingFolder, open_grouping_child, open_private_child, open_private_file,
    open_router_directory,
};
use switchboard_harness_baseline::RouterEndpoints;
use switchboard_workspace_extensions::skill_projection::{ProfileSync, project_workspaces};
use unicode_normalization::UnicodeNormalization;
use workspace_ids::WorkspaceId;

const ACCOUNTS: &str = "accounts";
const CLAUDE: &str = "claude";
const CONFIG: &str = "config";
const NOT_PRIVATE: &str = "expected a private 0700 directory owned by this user";
const UNSAVED: &str = "sign-in-unsaved";
const LOGIN_FILE: &str = ".credentials.json";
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
    router: Option<RouterEndpoints>,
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

/// A missing file is normal for Keychain login. Never modify Claude's own login.
fn check_login_file(config: &File) -> Result<(), Error> {
    open_private_file(config, LOGIN_FILE)
        .map(drop)
        .map_err(|_| invalid("unsafe Claude credentials file"))
}

/// The lock sits beside `config`, in the account's own folder.
fn lock_account_folder(folder: &File) -> Result<ClaudeDirectoryLockGuard, Error> {
    match try_lock_profile_folder(folder) {
        Ok(file) => Ok(ClaudeDirectoryLockGuard { _file: file }),
        Err(ProfileLockFileError::Busy) => Err(Error::DirectoryLockBusy),
        Err(ProfileLockFileError::Unsafe) => Err(invalid("unsafe profile lock")),
        Err(ProfileLockFileError::Io(error)) => Err(error.into()),
    }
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
            router: None,
        };
        manager.check_default_overlap()?;
        Ok(manager)
    }

    /// The running Router. Its servers are left out of what a profile copies from the
    /// person's settings, also under a name that is not ours.
    #[must_use]
    pub fn with_router(mut self, router: Option<RouterEndpoints>) -> Self {
        self.router = router;
        self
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

    /// Open the folder of every managed Claude account. `None` when `accounts` or
    /// `claude` does not exist and may not be created.
    fn open_managed_root(&self, missing: MissingFolder) -> Result<Option<File>, Error> {
        self.check_default_overlap()?;
        let mut folder = open_router_directory(&self.router_root)
            .map_err(|_| invalid("router root must be owned by this user and not shared"))?;
        let mut path = self.router_root.clone();
        for name in [ACCOUNTS, CLAUDE] {
            path.push(name);
            if missing == MissingFolder::Refuse && fs::symlink_metadata(&path).is_err() {
                return Ok(None);
            }
            folder = open_grouping_child(&folder, name, missing)
                .map_err(|_| invalid("expected a folder of this user that is not a link"))?;
        }
        Ok(Some(folder))
    }

    fn open_account_folder(
        &self,
        id: AccountProfileId,
        missing: MissingFolder,
    ) -> Result<File, Error> {
        let managed = self
            .open_managed_root(missing)?
            .ok_or_else(|| invalid("unsafe profile directory"))?;
        open_private_child(&managed, &String::from(id), missing).map_err(|_| invalid(NOT_PRIVATE))
    }

    /// Create or verify every owned directory from `accounts` down to `config`, each
    /// opened from the one above it. Answers the account's own folder.
    fn prepare_chain(&self, profile: &AccountProfile) -> Result<File, Error> {
        self.profile_root(profile)?;
        let folder = self.open_account_folder(profile.profile_id, MissingFolder::Create)?;
        let config = open_private_child(&folder, CONFIG, MissingFolder::Create)
            .map_err(|_| invalid(NOT_PRIVATE))?;
        self.check_default_overlap()?;
        check_login_file(&config)?;
        Ok(folder)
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
        sync_personal_files(
            &self.default_claude_home,
            &home.config_dir,
            self.router.as_ref(),
        )?;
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
        lock_account_folder(&self.prepare_chain(profile)?)
    }

    /// Create the evidence before launching a new login. Never replace an existing entry.
    pub fn mark_unsaved_sign_in(&self, profile: &AccountProfile) -> Result<(), Error> {
        let dir = self.prepare_chain(profile)?;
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
        match open_private_file(dir, UNSAVED) {
            Ok(Some(file)) => Ok(file.metadata()?.len() == 0),
            Ok(None) | Err(CustodyError::UnsafeStorage) => Ok(false),
            Err(_) => Err(invalid("cannot inspect sign-in marker")),
        }
    }

    pub fn clear_unsaved_sign_in(&self, id: AccountProfileId) -> Result<(), Error> {
        let dir = self.open_account_folder(id, MissingFolder::Refuse)?;
        if !Self::has_marker(&dir)? {
            return Err(invalid("sign-in marker missing or invalid"));
        }
        rustix::fs::unlinkat(&dir, UNSAVED, rustix::fs::AtFlags::empty())
            .map_err(|_| invalid("cannot clear sign-in marker"))?;
        dir.sync_all()?;
        Ok(())
    }

    pub(crate) fn recovery_candidates(&self) -> Result<Vec<AccountProfileId>, Error> {
        if self.open_managed_root(MissingFolder::Refuse)?.is_none() {
            return Ok(Vec::new());
        }
        let mut ids = Vec::new();
        for item in fs::read_dir(self.managed_root())? {
            let entry = item?;
            if entry.file_type()?.is_dir()
                && let Ok(name) = entry.file_name().into_string()
                && let Ok(id) = AccountProfileId::try_from(name)
                && Self::has_marker(&self.open_account_folder(id, MissingFolder::Refuse)?)?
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
        let config_dir = self.managed_root().join(String::from(id)).join(CONFIG);
        let folder = self.open_account_folder(id, MissingFolder::Refuse)?;
        let config = open_private_child(&folder, CONFIG, MissingFolder::Refuse)
            .map_err(|_| invalid(NOT_PRIVATE))?;
        check_login_file(&config)?;
        let lock = lock_account_folder(&folder)?;
        if !Self::has_marker(&folder)? {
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
        self.open_account_folder(home.profile_id, MissingFolder::Refuse)?;
        fs::remove_dir_all(self.managed_root().join(String::from(home.profile_id)))?;
        Ok(())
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
