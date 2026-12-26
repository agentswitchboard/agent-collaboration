//! Keep every child lookup relative to the verified directory handle.
use crate::{
    custody_backend::MAX_SAFE_JS_INTEGER, data_key::DataKeyCreation, sealed_envelope::random_bytes,
};
use crate::{custody_backend::WriteOutcome, error::CustodyError};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use rustix::io::Errno;
use std::{
    fs::{DirBuilder, File},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::Path,
};
use zeroize::Zeroizing;

const LOCK: &str = ".custody.lock";
const FOLDER_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

pub fn ensure_private_directory(path: &Path) -> Result<(), CustodyError> {
    PrivateDirectory::open(path, 0, DataKeyCreation::MayCreate).map(drop)
}

/// Whether a missing folder may be created on the way to an account's own folder.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MissingFolder {
    Create,
    Refuse,
}

fn open_folder_no_follow(path: &Path) -> Result<File, CustodyError> {
    fs::open(path, FOLDER_FLAGS, Mode::empty())
        .map(File::from)
        .map_err(|_| CustodyError::UnsafeStorage)
}

fn verify_owned_folder(folder: &File) -> Result<std::fs::Metadata, CustodyError> {
    let meta = folder.metadata().map_err(storage_error)?;
    if !meta.is_dir() || meta.uid() != rustix::process::geteuid().as_raw() {
        return Err(CustodyError::UnsafeStorage);
    }
    Ok(meta)
}

fn verify_private_folder(folder: &File) -> Result<(), CustodyError> {
    if verify_owned_folder(folder)?.mode() & 0o7777 != 0o700 {
        return Err(CustodyError::UnsafeStorage);
    }
    Ok(())
}

/// Open a folder this user alone may read, write and list. It is not a link.
pub fn open_private_directory(path: &Path) -> Result<File, CustodyError> {
    let folder = open_folder_no_follow(path)?;
    verify_private_folder(&folder)?;
    Ok(folder)
}

/// Open a real folder of this user, whatever its mode.
pub fn open_owned_directory(path: &Path) -> Result<File, CustodyError> {
    let folder = open_folder_no_follow(path)?;
    verify_owned_folder(&folder)?;
    Ok(folder)
}

/// Open the Router's own folder: a real folder of this user that nobody else can write.
pub fn open_router_directory(path: &Path) -> Result<File, CustodyError> {
    let folder = open_folder_no_follow(path)?;
    if verify_owned_folder(&folder)?.mode() & 0o022 != 0 {
        return Err(CustodyError::UnsafeStorage);
    }
    Ok(folder)
}

fn open_child(parent: &File, name: &str, missing: MissingFolder) -> Result<File, CustodyError> {
    if Path::new(name).file_name() != Some(name.as_ref()) || name.contains('/') {
        return Err(CustodyError::UnsafeStorage);
    }
    if missing == MissingFolder::Create {
        match fs::mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(_) => return Err(CustodyError::UnsafeStorage),
        }
    }
    fs::openat(parent, name, FOLDER_FLAGS, Mode::empty())
        .map(File::from)
        .map_err(|_| CustodyError::UnsafeStorage)
}

/// Open a child that only groups other folders. It must be a real folder of this user,
/// and its mode does not matter: everything private below it is checked by itself.
pub fn open_grouping_child(
    parent: &File,
    name: &str,
    missing: MissingFolder,
) -> Result<File, CustodyError> {
    let child = open_child(parent, name, missing)?;
    verify_owned_folder(&child)?;
    Ok(child)
}

/// Open a single private child of an already verified folder without following links.
pub fn open_private_child(
    parent: &File,
    name: &str,
    missing: MissingFolder,
) -> Result<File, CustodyError> {
    let child = open_child(parent, name, missing)?;
    verify_private_folder(&child)?;
    Ok(child)
}

/// Open a single child of an already verified profile directory without following links.
pub fn ensure_private_child(parent: &File, name: &str) -> Result<File, CustodyError> {
    open_private_child(parent, name, MissingFolder::Create)
}

/// Open a login file an agent program keeps in its account's folder: no link, one name,
/// mode 0600, this user. `None` when there is no such file.
pub fn open_private_file(folder: &File, name: &str) -> Result<Option<File>, CustodyError> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = match fs::openat(folder, name, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(CustodyError::UnsafeStorage),
    };
    verify_private_file(&file)?;
    Ok(Some(file))
}

fn verify_private_file(file: &File) -> Result<(), CustodyError> {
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
        let fd = fs::open(path, FOLDER_FLAGS, Mode::empty()).map_err(|e| {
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
        verify_private_folder(&self.directory)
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
        verify_private_file(&file)?;
        fs::flock(&file, fs::FlockOperation::LockExclusive).map_err(storage_error)?;
        verify_private_file(&file)?;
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
        open_private_file(&self.directory, name)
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
            verify_private_file(&file)?;
            file.write_all(bytes).map_err(storage_error)?;
            file.sync_all().map_err(storage_error)?;
            verify_private_file(&file)?;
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

#[cfg(test)]
#[path = "private_directory_test.rs"]
mod tests;
