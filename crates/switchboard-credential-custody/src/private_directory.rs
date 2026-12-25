//! Keep every child lookup relative to the verified directory handle.
use crate::{
    custody_backend::MAX_SAFE_JS_INTEGER, data_key::DataKeyCreation, sealed_envelope::random_bytes,
};
use crate::{custody_backend::WriteOutcome, error::CustodyError};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use rustix::io::Errno;
use std::{
    collections::BTreeMap,
    fs::{DirBuilder, File},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::Path,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use switchboard_account_contracts::{
    AccountProfile, AccountProfileId, BusyAccounts, WaitEnd, retry_profile_lock,
};
use tokio::sync::{Mutex as AsyncMutex, Notify, OwnedMutexGuard};
use zeroize::Zeroizing;

/// Keeps the file and local queue locked until the verified identity is saved.
pub struct ProfileSaveGuard {
    _file: File,
    _queue: OwnedMutexGuard<()>,
}
impl ProfileSaveGuard {
    pub fn new(file: File, queue: OwnedMutexGuard<()>) -> Self {
        Self {
            _file: file,
            _queue: queue,
        }
    }
}

type ProfileQueues = BTreeMap<AccountProfileId, Weak<AsyncMutex<()>>>;

/// Cloned managers share a queue per profile. Only another process should
/// contend for the file lock. Idle queues are reclaimed on the next lookup.
#[derive(Clone, Debug, Default)]
pub struct ProfileLocks {
    queues: Arc<Mutex<ProfileQueues>>,
}

tokio::task_local! {
    static CONTENTION: (Arc<Notify>, WaitEnd);
    static WAIT_REPORT: Box<dyn Fn(&str) + Send + Sync>;
}

impl ProfileLocks {
    pub fn probe_wait_end() -> WaitEnd {
        CONTENTION
            .try_with(|(_, end)| *end)
            .unwrap_or(WaitEnd::UntilFree)
    }

    /// Scope contention to this probe, even when several probes share one task.
    pub async fn observe_contention<F: Future>(
        waiting: Arc<Notify>,
        end: WaitEnd,
        work: F,
    ) -> F::Output {
        CONTENTION.scope((waiting, end), work).await
    }

    pub async fn with_wait_reporter<F: Future>(
        report: impl Fn(&str) + Send + Sync + 'static,
        work: F,
    ) -> F::Output {
        WAIT_REPORT.scope(Box::new(report), work).await
    }

    pub async fn acquire<T, E, F, S>(
        &self,
        profile: &AccountProfile,
        end: WaitEnd,
        attempt: impl FnMut() -> F,
        busy: impl Fn(&E) -> bool,
        sleep: impl Fn(Duration) -> S,
    ) -> Result<(T, OwnedMutexGuard<()>), E>
    where
        E: From<BusyAccounts>,
        F: Future<Output = Result<T, E>>,
        S: Future<Output = ()>,
    {
        let queue = {
            let mut queues = self
                .queues
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            queues.retain(|_, queue| queue.strong_count() > 0);
            let entry = queues.entry(profile.profile_id).or_default();
            entry.upgrade().unwrap_or_else(|| {
                let queue = Arc::new(AsyncMutex::new(()));
                *entry = Arc::downgrade(&queue);
                queue
            })
        };
        let first_wait = Notify::new();
        let waiting = || {
            first_wait.notify_one();
            let _ = CONTENTION.try_with(|(signal, _)| signal.notify_one());
        };
        let work = async {
            let guard = match queue.clone().try_lock_owned() {
                Ok(guard) => guard,
                Err(_) => {
                    waiting();
                    queue.lock_owned().await
                }
            };
            let result = retry_profile_lock(attempt, busy, waiting, &sleep).await?;
            Ok((result, guard))
        };
        tokio::pin!(work);
        tokio::select! {
            biased;
            result = &mut work => return result,
            () = first_wait.notified() => {}
        }
        // A healthy holder finishes a 15-second check and a file sync in
        // under 30 seconds. Twice that indicates a stuck updater.
        const STUCK_UPDATE: Duration = Duration::from_secs(60);
        let deadline = async {
            match end {
                WaitEnd::OneMinute => sleep(STUCK_UPDATE).await,
                WaitEnd::UntilFree => std::future::pending().await,
            }
        };
        let notice = sleep(Duration::from_secs(10));
        tokio::pin!(deadline, notice);
        let mut reported = false;
        loop {
            tokio::select! {
                biased;
                () = &mut notice, if !reported => {
                    reported = true;
                    let mut message = format!("Waiting: this account is being updated. {:?}", profile.harness);
                    let label = profile.label.as_str();
                    if !label.contains('@') {
                        message.push(' ');
                        message.push_str(label);
                    }
                    if WAIT_REPORT.try_with(|report| report(&message)).is_err() {
                        tracing::info!("{message}");
                    }
                }
                () = &mut deadline => return Err(BusyAccounts::one(profile.label.clone()).into()),
                result = &mut work => return result,
            }
        }
    }
}

const LOCK: &str = ".custody.lock";

pub fn ensure_private_directory(path: &Path) -> Result<(), CustodyError> {
    PrivateDirectory::open(path, 0, DataKeyCreation::MayCreate).map(drop)
}

/// Open a single child of an already verified profile directory without following links.
pub fn ensure_private_child(parent: &File, name: &str) -> Result<File, CustodyError> {
    if Path::new(name).file_name() != Some(name.as_ref()) || name.contains('/') {
        return Err(CustodyError::UnsafeStorage);
    }
    match fs::mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(_) => return Err(CustodyError::UnsafeStorage),
    }
    let fd = fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| CustodyError::UnsafeStorage)?;
    let child = PrivateDirectory {
        directory: File::from(fd),
        opened_at_ms: 0,
    };
    child.verify_root()?;
    Ok(child.directory)
}

pub(crate) struct PrivateDirectory {
    directory: File,
    opened_at_ms: u64,
}

fn storage_error(_: impl std::fmt::Debug) -> CustodyError {
    CustodyError::StorageFailure
}

impl PrivateDirectory {
    pub(crate) fn open(
        root: &Path,
        now_ms: i64,
        creation: DataKeyCreation,
    ) -> Result<Self, CustodyError> {
        if !(0..=MAX_SAFE_JS_INTEGER).contains(&now_ms) {
            return Err(CustodyError::InvalidTimestamp);
        }
        let path = root.components().as_path();
        if creation == DataKeyCreation::MayCreate {
            match DirBuilder::new().mode(0o700).create(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(storage_error(e)),
            }
        }
        let fd = fs::open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| {
            if e == Errno::NOENT {
                CustodyError::KeyMissing
            } else {
                CustodyError::UnsafeStorage
            }
        })?;
        let directory = Self {
            directory: File::from(fd),
            opened_at_ms: u64::try_from(now_ms).map_err(storage_error)?,
        };
        directory.verify_root()?;
        Ok(directory)
    }

    fn verify_root(&self) -> Result<(), CustodyError> {
        let meta = self.directory.metadata().map_err(storage_error)?;
        if !meta.is_dir()
            || meta.mode() & 0o7777 != 0o700
            || meta.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(CustodyError::UnsafeStorage);
        }
        Ok(())
    }

    // Open a new description per call. Sharing one description would let
    // concurrent threads on the same backend share the exclusive lock.
    pub(crate) fn lock(&self, creation: DataKeyCreation) -> Result<File, CustodyError> {
        self.verify_root()?;
        let flags = OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let open_existing = || fs::openat(&self.directory, LOCK, flags, Mode::empty());
        // Only the first provisioner creates the lock. Every loser opens the
        // published inode with the same link and mode checks as the winner.
        let opened = match creation {
            DataKeyCreation::MustExist => open_existing(),
            DataKeyCreation::MayCreate => match fs::openat(
                &self.directory,
                LOCK,
                flags | OFlags::CREATE | OFlags::EXCL,
                Mode::from_raw_mode(0o600),
            ) {
                Err(Errno::EXIST | Errno::NOENT) => open_existing(),
                result => result,
            },
        };
        let fd = opened.map_err(|e| {
            if e == Errno::NOENT {
                CustodyError::KeyMissing
            } else {
                CustodyError::UnsafeStorage
            }
        })?;
        let file = File::from(fd);
        Self::verify_file(&file)?;
        fs::flock(&file, fs::FlockOperation::LockExclusive).map_err(storage_error)?;
        Self::verify_file(&file)?;
        Ok(file)
    }

    /// The caller holds the same exclusive lock that protects publish through rename.
    pub(crate) fn sweep_interrupted_writes(&self) -> Result<(), CustodyError> {
        self.verify_root()?;
        let mut removed = false;
        for entry in fs::Dir::read_from(&self.directory).map_err(storage_error)? {
            let entry = entry.map_err(storage_error)?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            if name
                .strip_prefix('.')
                .and_then(|s| s.strip_suffix(".tmp"))
                .and_then(crate::custody_backend::canonical_uuid)
                .is_none()
            {
                continue;
            }
            // Never open special files. Recheck the descriptor and inode without following links.
            let Ok(stat) = fs::statat(&self.directory, name, AtFlags::SYMLINK_NOFOLLOW) else {
                continue;
            };
            if fs::FileType::from_raw_mode(stat.st_mode) != fs::FileType::RegularFile {
                continue;
            }
            let Ok(Some(file)) = self.checked_file(name) else {
                continue;
            };
            let metadata = file.metadata().map_err(storage_error)?;
            if metadata.ino() != stat.st_ino {
                continue;
            }
            match fs::unlinkat(&self.directory, name, AtFlags::empty()) {
                Ok(()) => removed = true,
                Err(Errno::NOENT) => {}
                Err(e) => return Err(storage_error(e)),
            }
        }
        if removed {
            self.directory.sync_all().map_err(storage_error)?;
        }
        Ok(())
    }

    pub(crate) fn has_records(&self) -> Result<bool, CustodyError> {
        for entry in fs::Dir::read_from(&self.directory).map_err(storage_error)? {
            if entry
                .map_err(storage_error)?
                .file_name()
                .to_bytes()
                .ends_with(b".sealed.v1")
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn checked_file(&self, name: &str) -> Result<Option<File>, CustodyError> {
        self.verify_root()?;
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let file = match fs::openat(&self.directory, name, flags, Mode::empty()) {
            Ok(fd) => File::from(fd),
            Err(Errno::NOENT) => return Ok(None),
            Err(_) => return Err(CustodyError::UnsafeStorage),
        };
        Self::verify_file(&file)?;
        Ok(Some(file))
    }

    fn verify_file(file: &File) -> Result<(), CustodyError> {
        let meta = file.metadata().map_err(storage_error)?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.mode() & 0o7777 != 0o600
            || meta.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(CustodyError::UnsafeStorage);
        }
        Ok(())
    }

    pub(crate) fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, CustodyError> {
        let Some(mut file) = self.checked_file(name)? else {
            return Ok(None);
        };
        let size = usize::try_from(file.metadata().map_err(storage_error)?.len())
            .map_err(storage_error)?;
        let mut bytes = Zeroizing::new(Vec::new());
        bytes.try_reserve_exact(size).map_err(storage_error)?;
        bytes.resize(size, 0);
        file.read_exact(&mut bytes).map_err(storage_error)?;
        if file.metadata().map_err(storage_error)?.len() != bytes.len() as u64 {
            return Err(CustodyError::StorageFailure);
        }
        Ok(Some(bytes))
    }

    pub(crate) fn publish(
        &self,
        name: &str,
        bytes: &[u8],
        replace: bool,
    ) -> Result<WriteOutcome, CustodyError> {
        if self.checked_file(name)?.is_some() && !replace {
            return Ok(WriteOutcome::AlreadyPresent);
        }
        let entropy = random_bytes::<10>()?;
        let nonce =
            uuid::Builder::from_unix_timestamp_millis(self.opened_at_ms, &entropy).into_uuid();
        let temp = format!(".{nonce}.tmp");
        let flags =
            OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::WRONLY | OFlags::CLOEXEC;
        let fd = fs::openat(&self.directory, &temp, flags, Mode::from_raw_mode(0o600))
            .map_err(storage_error)?;
        let mut file = File::from(fd);
        let result = (|| {
            Self::verify_file(&file)?;
            file.write_all(bytes).map_err(storage_error)?;
            file.sync_all().map_err(storage_error)?;
            Self::verify_file(&file)?;
            if self.checked_file(name)?.is_some() && !replace {
                return Ok(WriteOutcome::AlreadyPresent);
            }
            fs::renameat(&self.directory, &temp, &self.directory, name).map_err(storage_error)?;
            Ok(WriteOutcome::Created)
        })();
        if result != Ok(WriteOutcome::Created) {
            fs::unlinkat(&self.directory, &temp, AtFlags::empty()).map_err(storage_error)?;
        }
        self.directory.sync_all().map_err(storage_error)?;
        result
    }

    pub(crate) fn delete(&self, name: &str) -> Result<bool, CustodyError> {
        if self.checked_file(name)?.is_none() {
            return Ok(false);
        }
        match fs::unlinkat(&self.directory, name, AtFlags::empty()) {
            Ok(()) => {
                self.directory.sync_all().map_err(storage_error)?;
                Ok(true)
            }
            Err(Errno::NOENT) => Ok(false),
            Err(e) => Err(storage_error(e)),
        }
    }
}
