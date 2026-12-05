//! Private-file (`0600`) and no-follow boundary checks for `credentials.sqlite`
//! and its SQLite sidecars (`-wal`, `-shm`).

use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FileIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

#[derive(Debug)]
pub(crate) enum PrivateFileError {
    InvalidPath,
    Io(io::Error),
}

pub(crate) fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(suffix);
    PathBuf::from(raw)
}

/// Validates parent directory and opens/creates the main credentials database
/// with `O_NOFOLLOW`, tightening its mode via fd-based `fchmod(0o600)` and
/// checking any existing `-wal`/`-shm` sidecars the same way.
pub(crate) fn prepare_private_database(path: &Path) -> Result<FileIdentity, PrivateFileError> {
    verify_parent_directory(path)?;
    let main_identity = open_and_tighten_private_file(path, true)?;
    for suffix in ["-wal", "-shm"] {
        let leaf = sidecar_path(path, suffix);
        match open_and_tighten_private_file(&leaf, false) {
            Ok(_) => {}
            Err(PrivateFileError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(main_identity)
}

/// Tightens sidecar permissions via fd-based `fchmod(0o600)` and verifies that
/// the main database file still resolves to the exact `(dev, ino)` identity
/// observed before SQLite opened the path.
pub(crate) fn verify_post_open_identity(
    path: &Path,
    expected: FileIdentity,
) -> Result<(), PrivateFileError> {
    let observed = open_and_tighten_private_file(path, false)?;
    if observed != expected {
        return Err(PrivateFileError::InvalidPath);
    }
    for suffix in ["-wal", "-shm"] {
        let leaf = sidecar_path(path, suffix);
        match open_and_tighten_private_file(&leaf, false) {
            Ok(_) => {}
            Err(PrivateFileError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Verifies an existing database and its sidecars for a read-only open using
/// `O_NOFOLLOW` without creating or mutating any file. Returns `Ok(None)` when
/// the database file does not exist.
pub(crate) fn verify_existing_database_for_read(
    path: &Path,
) -> Result<Option<FileIdentity>, PrivateFileError> {
    verify_parent_directory(path)?;
    let identity = match inspect_regular_no_follow(path) {
        Ok(identity) => identity,
        Err(PrivateFileError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    for suffix in ["-wal", "-shm"] {
        let leaf = sidecar_path(path, suffix);
        match inspect_regular_no_follow(&leaf) {
            Ok(_) => {}
            Err(PrivateFileError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(Some(identity))
}

/// Confirms a previously verified read-only file still matches `(dev, ino)`
/// after SQLite opens it (closing pathname-swap TOCTOU windows).
pub(crate) fn confirm_read_identity(
    path: &Path,
    expected: FileIdentity,
) -> Result<(), PrivateFileError> {
    let observed = inspect_regular_no_follow(path)?;
    if observed != expected {
        return Err(PrivateFileError::InvalidPath);
    }
    Ok(())
}

fn verify_parent_directory(path: &Path) -> Result<(), PrivateFileError> {
    let Some(parent) = path.parent() else {
        return Err(PrivateFileError::InvalidPath);
    };
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    match fs::symlink_metadata(parent) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(()),
        Ok(_) => Err(PrivateFileError::InvalidPath),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(PrivateFileError::Io(error)),
    }
}

#[cfg(unix)]
fn open_and_tighten_private_file(
    path: &Path,
    create_if_missing: bool,
) -> Result<FileIdentity, PrivateFileError> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    let open_flags =
        i32::try_from((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits())
            .unwrap_or(0);
    let mut options = fs::OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(create_if_missing)
        .mode(0o600)
        .custom_flags(open_flags);
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if is_symlink_or_non_regular_open_error(&error) => {
            return Err(PrivateFileError::InvalidPath);
        }
        Err(error) => return Err(PrivateFileError::Io(error)),
    };
    let metadata = file.metadata().map_err(PrivateFileError::Io)?;
    if !metadata.file_type().is_file() {
        return Err(PrivateFileError::InvalidPath);
    }
    if metadata.permissions().mode() & 0o777 != 0o600 {
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(PrivateFileError::Io)?;
    }
    Ok(FileIdentity {
        dev: metadata.dev(),
        ino: metadata.ino(),
    })
}

#[cfg(not(unix))]
fn open_and_tighten_private_file(
    path: &Path,
    create_if_missing: bool,
) -> Result<FileIdentity, PrivateFileError> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(create_if_missing)
        .open(path)
        .map_err(PrivateFileError::Io)?;
    let metadata = file.metadata().map_err(PrivateFileError::Io)?;
    if !metadata.file_type().is_file() {
        return Err(PrivateFileError::InvalidPath);
    }
    Ok(FileIdentity {})
}

#[cfg(unix)]
fn inspect_regular_no_follow(path: &Path) -> Result<FileIdentity, PrivateFileError> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let open_flags =
        i32::try_from((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits())
            .unwrap_or(0);
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(open_flags)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if is_symlink_or_non_regular_open_error(&error) => {
            return Err(PrivateFileError::InvalidPath);
        }
        Err(error) => return Err(PrivateFileError::Io(error)),
    };
    let metadata = file.metadata().map_err(PrivateFileError::Io)?;
    if !metadata.file_type().is_file() {
        return Err(PrivateFileError::InvalidPath);
    }
    Ok(FileIdentity {
        dev: metadata.dev(),
        ino: metadata.ino(),
    })
}

#[cfg(not(unix))]
fn inspect_regular_no_follow(path: &Path) -> Result<FileIdentity, PrivateFileError> {
    let metadata = fs::symlink_metadata(path).map_err(PrivateFileError::Io)?;
    if !metadata.file_type().is_file() {
        return Err(PrivateFileError::InvalidPath);
    }
    Ok(FileIdentity {})
}

#[cfg(unix)]
fn is_symlink_or_non_regular_open_error(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(code) if code == rustix::io::Errno::LOOP.raw_os_error()
            || code == rustix::io::Errno::ISDIR.raw_os_error()
    )
}
