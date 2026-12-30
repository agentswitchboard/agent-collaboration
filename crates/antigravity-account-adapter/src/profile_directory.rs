//! The only owner of managed Antigravity Gemini directory creation, verification and locking.
use crate::AntigravityAdapterError as Error;
use std::{
    fs::{self, File, Metadata},
    io::ErrorKind,
    os::unix::fs::symlink,
    path::{Component, Path, PathBuf},
};
use switchboard_account_contracts::{
    AccountDirectoryLockPort, AccountHarnessKind, AccountProfile, AccountProfileId,
    AdapterPortError, HarnessAuthMethod,
};
use switchboard_account_profile_lock::{ProfileLockFileError, try_lock_profile_folder};
use switchboard_credential_custody::{
    MissingFolder, ensure_private_directory, open_grouping_child, open_private_child,
    open_private_file, open_router_directory,
};
use switchboard_harness_baseline::RouterEndpoints;

const ACCOUNTS: &str = "accounts";
const ANTIGRAVITY: &str = "antigravity";
const GEMINI: &str = "gemini";
const APP_DATA: &str = "app-data";
const PROBE_HOME: &str = ".probe-home";
const OAUTH_FILES: [&str; 3] = [
    "antigravity-oauth-token-unified",
    "antigravity-oauth-token-unified-session",
    "antigravity-oauth-token",
];
const NOT_PRIVATE: &str = "expected a private 0700 directory owned by this user";
const SKILLS: &str = "skills";
const PLUGINS: &str = "plugins";

/// `home` is the Router's profile directory, independent of the user's `HOME`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityProfileHome {
    pub profile_id: AccountProfileId,
    pub home: PathBuf,
    pub gemini_dir: PathBuf,
    pub app_data_dir: PathBuf,
    pub skill_roots: Vec<PathBuf>,
}

impl AntigravityProfileHome {
    pub(crate) fn probe_home(&self) -> PathBuf {
        self.home.join(PROBE_HOME)
    }

    /// Called under profile.lock. agy 1.6.4 only accepts directory flags on
    /// ACP. Status and quota locate the same state through HOME instead.
    pub(crate) fn ensure_probe_links(&self) -> Result<(), Error> {
        let probe_home = self.probe_home();
        ensure_private_directory(&probe_home).map_err(|_| invalid(NOT_PRIVATE))?;
        ensure_probe_link(&self.gemini_dir.join("antigravity-cli"), &self.app_data_dir)?;
        ensure_probe_link(&probe_home.join(".gemini"), &self.gemini_dir)
    }
}

fn ensure_probe_link(link: &Path, target: &Path) -> Result<(), Error> {
    match existing(link)? {
        Some(meta) if meta.is_symlink() && fs::read_link(link)? == target => Ok(()),
        Some(_) => Err(invalid("probe path already belongs to another entry")),
        None => Ok(symlink(target, link)?),
    }
}

#[derive(Debug, Clone)]
pub struct AntigravityHomeManager {
    pub(crate) locks: switchboard_account_profile_lock::ProfileLocks,
    pub(crate) router_root: PathBuf,
    pub(crate) default_gemini_dir: PathBuf,
    pub(crate) router: Option<RouterEndpoints>,
}

pub struct AntigravityDirectoryLockGuard {
    _file: File,
}

impl AntigravityDirectoryLockGuard {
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

fn overlaps(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

/// Only inspect metadata. The official CLI owns the contents and refreshes the file.
fn check_oauth_token(app_data: &File, method: HarnessAuthMethod) -> Result<(), Error> {
    let mut has_login = false;
    for name in OAUTH_FILES {
        has_login |= open_private_file(app_data, name)
            .map_err(|_| invalid("unsafe OAuth token file"))?
            .is_some();
    }
    open_private_file(app_data, "jetski_state.pbtxt")
        .map_err(|_| invalid("unsafe Antigravity login state"))?;
    if has_login && method != HarnessAuthMethod::OAuth {
        return Err(Error::AuthMethodMismatch);
    }
    Ok(())
}

impl AntigravityHomeManager {
    /// The default Gemini directory supplies user extensions and config. Runtime
    /// and login state live exclusively under the Router's profile directory.
    pub fn for_router_root(router_root: &Path, default_gemini_dir: PathBuf) -> Result<Self, Error> {
        reject_relative_or_traversal(router_root)?;
        reject_relative_or_traversal(&default_gemini_dir)?;
        let manager = Self {
            router_root: router_root.to_owned(),
            locks: Default::default(),
            default_gemini_dir,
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
        self.router_root.join(ACCOUNTS).join(ANTIGRAVITY)
    }

    /// Refuse a managed area that equals, contains or sits inside the default Gemini
    /// directory, both as configured and after resolving any existing links.
    fn check_default_overlap(&self) -> Result<(), Error> {
        let managed = self.managed_root();
        if overlaps(&managed, &self.default_gemini_dir) {
            return Err(Error::GeminiDirectoryOverlap);
        }
        let default = fs::canonicalize(&self.default_gemini_dir).ok();
        let root = fs::canonicalize(&self.router_root).ok();
        if let (Some(default), Some(root)) = (default, root)
            && overlaps(&root.join(ACCOUNTS).join(ANTIGRAVITY), &default)
        {
            return Err(Error::GeminiDirectoryOverlap);
        }
        Ok(())
    }

    pub(crate) fn profile_root(&self, profile: &AccountProfile) -> Result<PathBuf, Error> {
        if profile.harness != AccountHarnessKind::Antigravity {
            return Err(Error::WrongHarness);
        }
        Ok(self.managed_root().join(String::from(profile.profile_id)))
    }

    /// The paths a profile uses. Nothing is created or checked on disk.
    pub fn home_paths(&self, profile: &AccountProfile) -> Result<AntigravityProfileHome, Error> {
        let home = self.profile_root(profile)?;
        let gemini_dir = home.join(GEMINI);
        let app_data_dir = gemini_dir.join(APP_DATA);
        Ok(AntigravityProfileHome {
            profile_id: profile.profile_id,
            skill_roots: vec![
                app_data_dir.join(SKILLS),
                gemini_dir.join("config").join(SKILLS),
                gemini_dir.join("config").join(PLUGINS),
            ],
            home,
            gemini_dir,
            app_data_dir,
        })
    }

    /// Create or verify every owned directory from `accounts` down to `app-data`, each
    /// opened from the one above it. Answers the account's own folder.
    fn open_chain(&self, profile: &AccountProfile) -> Result<File, Error> {
        self.profile_root(profile)?;
        self.check_default_overlap()?;
        let mut folder = open_router_directory(&self.router_root)
            .map_err(|_| invalid("router root must be owned by this user and not shared"))?;
        for name in [ACCOUNTS, ANTIGRAVITY] {
            folder = open_grouping_child(&folder, name, MissingFolder::Create)
                .map_err(|_| invalid("expected a folder of this user that is not a link"))?;
        }
        let private = |parent: &File, name: &str| {
            open_private_child(parent, name, MissingFolder::Create)
                .map_err(|_| invalid(NOT_PRIVATE))
        };
        let home = private(&folder, &String::from(profile.profile_id))?;
        let app_data = private(&private(&home, GEMINI)?, APP_DATA)?;
        self.check_default_overlap()?;
        check_oauth_token(&app_data, profile.auth_method)?;
        Ok(home)
    }

    pub(crate) fn prepare_chain(
        &self,
        profile: &AccountProfile,
    ) -> Result<AntigravityProfileHome, Error> {
        self.open_chain(profile)?;
        self.home_paths(profile)
    }

    /// The lock sits beside `gemini`, outside both the Host lock and the CLI's own tree.
    pub fn acquire_lock(
        &self,
        profile: &AccountProfile,
    ) -> Result<AntigravityDirectoryLockGuard, Error> {
        match try_lock_profile_folder(&self.open_chain(profile)?) {
            Ok(file) => Ok(AntigravityDirectoryLockGuard { _file: file }),
            Err(ProfileLockFileError::Busy) => Err(Error::DirectoryLockBusy),
            Err(ProfileLockFileError::Unsafe) => Err(invalid("unsafe profile lock")),
            Err(ProfileLockFileError::Io(error)) => Err(error.into()),
        }
    }
    pub(crate) fn remove_profile_home(
        &self,
        profile: &AccountProfile,
        _guard: &AntigravityDirectoryLockGuard,
    ) -> Result<(), Error> {
        self.prepare_chain(profile)?;
        fs::remove_dir_all(self.profile_root(profile)?)?;
        Ok(())
    }
    pub async fn sync_profile_with_retry(
        &self,
        profile: &AccountProfile,
        end: switchboard_account_contracts::WaitEnd,
        clock: &dyn crate::AntigravityClock,
    ) -> Result<
        switchboard_workspace_extensions::skill_projection::ProfileSync<AntigravityProfileHome>,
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
