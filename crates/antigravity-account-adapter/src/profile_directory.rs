//! The only owner of managed Antigravity Gemini directory creation, verification and locking.
use crate::AntigravityAdapterError as Error;
use fs2::FileExt;
use rustix::fs::{Mode, OFlags, open};
use std::{
    fs::{self, File, Metadata},
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, MetadataExt, symlink},
    path::{Component, Path, PathBuf},
};
use switchboard_account_contracts::{
    AccountDirectoryLockPort, AccountHarnessKind, AccountProfile, AccountProfileId,
    AdapterPortError, HarnessAuthMethod,
};

const ACCOUNTS: &str = "accounts";
const ANTIGRAVITY: &str = "antigravity";
const GEMINI: &str = "gemini";
const APP_DATA: &str = "app-data";
const PROBE_HOME: &str = ".probe-home";
const PROFILE_LOCK: &str = "profile.lock";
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
        ensure_private_directory(&probe_home)?;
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

/// Only inspect metadata. The official CLI owns the contents and refreshes the file.
fn check_oauth_token(app_data_dir: &Path, method: HarnessAuthMethod) -> Result<(), Error> {
    let path = app_data_dir.join("antigravity-oauth-token");
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = match open(&path, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::NOENT) => return Ok(()),
        Err(_) => return Err(invalid("cannot open OAuth token file")),
    };
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.mode() & 0o7777 != 0o600
        || meta.nlink() != 1
        || meta.uid() != effective_uid()
    {
        return Err(invalid("unsafe OAuth token file"));
    }
    if method != HarnessAuthMethod::OAuth {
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
        };
        manager.check_default_overlap()?;
        Ok(manager)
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

    fn check_router_root(&self) -> Result<(), Error> {
        let meta = open_directory(&self.router_root)?.metadata()?;
        if meta.uid() != effective_uid() || meta.mode() & 0o022 != 0 {
            return Err(invalid(
                "router root must be owned by this user and not shared",
            ));
        }
        Ok(())
    }

    /// Create or verify every owned directory from `accounts` down to `app-data`.
    pub(crate) fn prepare_chain(
        &self,
        profile: &AccountProfile,
    ) -> Result<AntigravityProfileHome, Error> {
        self.check_default_overlap()?;
        let home = self.home_paths(profile)?;
        self.check_router_root()?;
        let accounts = self.router_root.join(ACCOUNTS);
        let managed = self.managed_root();
        for dir in [
            &accounts,
            &managed,
            &home.home,
            &home.gemini_dir,
            &home.app_data_dir,
        ] {
            ensure_private_directory(dir)?;
        }
        self.check_default_overlap()?;
        check_oauth_token(&home.app_data_dir, profile.auth_method)?;
        Ok(home)
    }

    /// The lock sits beside `gemini`, outside both the Host lock and the CLI's own tree.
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
