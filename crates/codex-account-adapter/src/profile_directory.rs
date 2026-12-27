use crate::CodexAdapterError as Error;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};
use switchboard_account_contracts::{
    AccountDirectoryLockPort, AccountHarnessKind, AccountProfile, AccountProfileId,
    AdapterPortError, HarnessAuthMethod,
};
use switchboard_account_profile_lock::{ProfileLockFileError, try_lock_profile_folder};
use switchboard_credential_custody::{
    CustodyError, MissingFolder, ensure_private_directory, open_grouping_child,
    open_owned_directory, open_private_child, open_private_directory, open_private_file,
};
use switchboard_harness_baseline::RouterEndpoints;
use switchboard_workspace_extensions::skill_projection::ProfileSync;

const GROUPING_FOLDER: &str = "harness-profiles";
const LOGIN_FILE: &str = "auth.json";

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

    /// Codex keeps either kind of login of an account in this one file.
    pub fn has_login(&self) -> bool {
        self.root_dir.join(LOGIN_FILE).exists()
    }

    /// A login changes only while no server runs that would keep the old one.
    pub(crate) async fn refuse_running_server(&self) -> Result<(), Error> {
        match tokio::net::UnixStream::connect(&self.socket_path).await {
            Ok(_) => Err(Error::ServerRuns),
            Err(_) => Ok(()),
        }
    }

    pub(crate) fn launch_roots(&self, default_codex_home: &Path) -> Result<Vec<PathBuf>, Error> {
        let root = std::path::absolute(self.skills_root())?;
        let ambient = default_codex_home
            .parent()
            .map(std::path::absolute)
            .transpose()?;
        let mut roots = vec![root];
        // Codex reads this one through the profile's link to it.
        let personal = std::path::absolute(default_codex_home.join("skills"))?;
        if personal.is_dir() {
            roots.push(personal);
        }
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
    pub(crate) locks: switchboard_account_profile_lock::ProfileLocks,
    state_root: PathBuf,
    default_codex_home: PathBuf,
    router: Option<RouterEndpoints>,
}

/// An account's folder, brought up to date, with its lock. Whoever starts a program in the
/// folder holds this until the program answers on the account's socket or has ended. Nobody
/// else then finds the socket free and starts a second one there.
pub struct LockedProfileHome {
    pub home: ProfileHomeSpec,
    lock: switchboard_account_profile_lock::ProfileSaveGuard,
}

impl LockedProfileHome {
    /// The lock alone, for what was written into the folder under it.
    pub(crate) fn into_lock(self) -> switchboard_account_profile_lock::ProfileSaveGuard {
        self.lock
    }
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

fn not_private(_: CustodyError) -> Error {
    invalid("expected private 0700 directory")
}

fn not_grouping(_: CustodyError) -> Error {
    invalid("expected a folder of this user that is not a link")
}

fn reject_parent_traversal(path: &Path) -> Result<(), Error> {
    if path.components().any(|part| part == Component::ParentDir) {
        return Err(invalid("parent traversal"));
    }
    Ok(())
}

/// Open the folder that holds this login file. Above the state root, platform aliases
/// such as /var and /tmp are part of the configured location. Below it every folder is
/// opened from the one above it, so none of them can be a link.
pub(crate) fn open_auth_folder(path: &Path) -> Result<File, Error> {
    reject_parent_traversal(path)?;
    let home = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let Some(profiles) = home.parent().filter(|p| p.ends_with(GROUPING_FOLDER)) else {
        return open_owned_directory(home).map_err(|_| invalid("redirected auth directory"));
    };
    let state_root = profiles
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| invalid("missing state root"))?;
    let account = home
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid("unnamed account folder"))?;
    let root = open_private_directory(state_root).map_err(not_private)?;
    let profiles =
        open_grouping_child(&root, GROUPING_FOLDER, MissingFolder::Refuse).map_err(not_grouping)?;
    open_private_child(&profiles, account, MissingFolder::Refuse).map_err(not_private)
}

fn lock_account_folder(folder: &File) -> Result<DirectoryLockGuard, Error> {
    match try_lock_profile_folder(folder) {
        Ok(file) => Ok(DirectoryLockGuard { _file: file }),
        Err(ProfileLockFileError::Busy) => Err(Error::DirectoryLockBusy),
        Err(ProfileLockFileError::Unsafe) => Err(invalid("unsafe lock file")),
        Err(ProfileLockFileError::Io(error)) => Err(error.into()),
    }
}

impl CodexHomeManager {
    pub fn for_router_root(root: &Path, default_home: PathBuf) -> Result<Self, Error> {
        reject_parent_traversal(root)?;
        Ok(Self::new(root.to_owned(), default_home))
    }

    pub fn new(state_root: PathBuf, default_codex_home: PathBuf) -> Self {
        Self {
            locks: Default::default(),
            state_root,
            default_codex_home,
            router: None,
        }
    }

    /// The running Router. A profile gets its servers under their plain names, for the chats
    /// that a person begins there.
    #[must_use]
    pub fn with_router(mut self, router: Option<RouterEndpoints>) -> Self {
        self.router = router;
        self
    }

    fn private_root(&self) -> Result<(), Error> {
        reject_parent_traversal(&self.state_root)?;
        reject_parent_traversal(&self.default_codex_home)?;
        if self.state_root.starts_with(&self.default_codex_home) {
            return Err(invalid("state overlaps default home"));
        }
        ensure_private_directory(&self.state_root).map_err(not_private)
    }

    /// The Codex home of an account. It exists once its account was prepared.
    #[must_use]
    pub fn profile_folder(&self, profile_id: AccountProfileId) -> PathBuf {
        self.state_root
            .join("harness-profiles")
            .join(String::from(profile_id))
    }

    pub(crate) fn paths(&self, profile: &AccountProfile) -> Result<ProfileHomeSpec, Error> {
        if profile.harness != AccountHarnessKind::Codex {
            return Err(invalid("wrong harness"));
        }
        if profile.auth_method == HarnessAuthMethod::SetupToken {
            return Err(Error::UnsupportedAuthMethod);
        }
        reject_parent_traversal(&self.default_codex_home)?;
        let profile_id = profile.profile_id;
        let socket_path = socket_path_for(&self.state_root, profile_id)?;
        let root_dir = self.profile_folder(profile_id);
        Ok(ProfileHomeSpec {
            profile_id,
            auth_method: profile.auth_method,
            root_dir,
            socket_path,
        })
    }

    /// Create or verify every owned folder, each opened from the one above it. Answers the
    /// account's own folder.
    fn verify_managed_paths(
        &self,
        spec: &ProfileHomeSpec,
        missing: MissingFolder,
    ) -> Result<File, Error> {
        self.private_root()?;
        for dir in [
            self.state_root.join("harness-profiles"),
            self.state_root.join("s"),
        ] {
            if self.default_codex_home.starts_with(&dir) {
                return Err(invalid("managed area overlaps default home"));
            }
        }
        let root = open_private_directory(&self.state_root).map_err(not_private)?;
        let profiles =
            open_grouping_child(&root, GROUPING_FOLDER, missing).map_err(not_grouping)?;
        open_private_child(&root, "s", missing).map_err(not_private)?;
        let account = open_private_child(&profiles, &String::from(spec.profile_id), missing)
            .map_err(not_private)?;
        // Codex owns the subtree (including package symlinks). We only consume auth.json.
        open_private_file(&account, LOGIN_FILE).map_err(|_| invalid("unsafe auth file"))?;
        // Codex owns the socket entry and can leave a symlink after exit.
        Ok(account)
    }

    /// Keep the same lock through a login ceremony, including profile compilation.
    pub fn prepare_locked_profile_home(
        &self,
        profile: &AccountProfile,
    ) -> Result<(ProfileHomeSpec, DirectoryLockGuard), Error> {
        let (sync, guard) = self.sync_locked(profile)?;
        Ok((sync.home, guard))
    }

    pub async fn lock_for_save(
        &self,
        profile: &AccountProfile,
        clock: &dyn router_clock::RuntimeClock,
    ) -> Result<switchboard_account_profile_lock::ProfileSaveGuard, Error> {
        let spec = self.paths(profile)?;
        let (guard, queue) = self
            .locks
            .acquire(
                profile,
                switchboard_account_contracts::WaitEnd::UntilFree,
                || async {
                    lock_account_folder(&self.verify_managed_paths(&spec, MissingFolder::Refuse)?)
                },
                |error| matches!(error, Error::DirectoryLockBusy),
                |delay| clock.sleep_for(delay),
            )
            .await?;
        Ok(switchboard_account_profile_lock::ProfileSaveGuard::new(
            guard._file,
            queue,
        ))
    }

    pub async fn lock_prepared(
        &self,
        profile: &AccountProfile,
        end: switchboard_account_contracts::WaitEnd,
        clock: &dyn router_clock::RuntimeClock,
    ) -> Result<LockedProfileHome, Error> {
        let ((home, guard), queue) = self
            .locks
            .acquire(
                profile,
                end,
                || async {
                    let homes = self.clone();
                    let profile = profile.clone();
                    tokio::task::spawn_blocking(move || homes.prepare_locked_profile_home(&profile))
                        .await
                        .map_err(|_| Error::TransportUnavailable)?
                },
                |error| matches!(error, Error::DirectoryLockBusy),
                |delay| clock.sleep_for(delay),
            )
            .await?;
        Ok(LockedProfileHome {
            home,
            lock: switchboard_account_profile_lock::ProfileSaveGuard::new(guard._file, queue),
        })
    }

    fn sync_locked(
        &self,
        profile: &AccountProfile,
    ) -> Result<(ProfileSync<ProfileHomeSpec>, DirectoryLockGuard), Error> {
        let home = self.paths(profile)?;
        let guard = lock_account_folder(&self.verify_managed_paths(&home, MissingFolder::Create)?)?;
        let workspaces = crate::profile_compiler::sync_profile_files(
            &self.state_root,
            &self.default_codex_home,
            &home.root_dir,
            self.router.as_ref(),
        )?;
        Ok((ProfileSync { home, workspaces }, guard))
    }

    pub fn sync_profile(
        &self,
        profile: &AccountProfile,
    ) -> Result<ProfileSync<ProfileHomeSpec>, Error> {
        self.sync_locked(profile).map(|(home, _guard)| home)
    }

    pub fn prepare_profile_home(&self, profile: &AccountProfile) -> Result<ProfileHomeSpec, Error> {
        Ok(self.sync_profile(profile)?.home)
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
        let _guard =
            lock_account_folder(&self.verify_managed_paths(&spec, MissingFolder::Refuse)?)?;
        if existing(&spec.socket_path)?.is_some() {
            fs::remove_file(spec.socket_path)?;
        }
        fs::remove_dir_all(spec.root_dir)?;
        Ok(())
    }

    pub async fn discard_new_profile(
        &self,
        profile: &AccountProfile,
        store: &impl switchboard_account_contracts::AccountProfileStorePort,
        clock: &dyn router_clock::RuntimeClock,
        backend: &dyn switchboard_credential_custody::SecretCustodyBackend,
    ) -> Result<(), Error> {
        let spec = self.paths(profile)?;
        let _guard = self.lock_for_save(profile, clock).await?;
        if store
            .load_profile(profile.profile_id)
            .await
            .map_err(|_| Error::TransportUnavailable)?
            .is_some()
        {
            return Err(invalid("profile already saved"));
        }
        backend
            .delete_secret(
                &switchboard_credential_custody::CustodyAccountKey::harness_token(
                    profile.profile_id,
                ),
            )
            .map_err(|_| Error::TransportUnavailable)?;
        if existing(&spec.socket_path)?.is_some() {
            fs::remove_file(&spec.socket_path)?;
        }
        fs::remove_dir_all(spec.root_dir)?;
        Ok(())
    }
    pub async fn sync_profile_with_retry(
        &self,
        profile: &AccountProfile,
        end: switchboard_account_contracts::WaitEnd,
        clock: &dyn router_clock::RuntimeClock,
    ) -> Result<
        switchboard_workspace_extensions::skill_projection::ProfileSync<ProfileHomeSpec>,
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
                        .map_err(|_| Error::TransportUnavailable)?
                },
                |error| matches!(error, Error::DirectoryLockBusy),
                |delay| clock.sleep_for(delay),
            )
            .await
            .map(|(result, _guard)| result)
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
            lock_account_folder(&homes.verify_managed_paths(&home, MissingFolder::Create)?)
        })
        .await
        .map_err(|_| AdapterPortError::Unavailable)?
        .map_err(Into::into)
    }
}

#[cfg(test)]
#[path = "profile_directory_test.rs"]
mod tests;
