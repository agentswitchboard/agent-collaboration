//! Owner-private KEK document file loader for the Tokio Central host
//! (Track 1 v5 §4.6).
//!
//! Opens the containing directory and the regular file with `O_NOFOLLOW` and
//! checks ownership (`uid == geteuid`) and permissions on the open descriptors
//! (directory `& 0o077 == 0`, file `& 0o777 == 0o600`), failing closed without
//! ever leaking secret bytes in errors.

use collaboration_central_core::ticket_key_envelope::{KekDocument, KekDocumentError};
use rustix::fs::{FileType, Mode, OFlags};
use rustix::io::Errno;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const MAX_KEK_FILE_BYTES: u64 = 64 * 1024;
const PRIVATE_FILE_MODE: rustix::fs::RawMode = 0o600;

#[derive(Debug, thiserror::Error)]
pub enum KekFileError {
    #[error("KEK path {} has no containing directory or file name", .0.display())]
    InvalidPath(PathBuf),
    #[error(
        "KEK containing directory {} must be an owner-only (0700) directory owned by this user, not a symlink",
        .0.display()
    )]
    UnsafeDirectory(PathBuf),
    #[error(
        "KEK file {} must be a regular owner-only (0600) file owned by this user, not a symlink",
        .0.display()
    )]
    UnsafeFile(PathBuf),
    #[error("KEK file {} exceeds the maximum allowed size", .0.display())]
    Oversized(PathBuf),
    #[error("KEK file {} is not valid UTF-8", .0.display())]
    InvalidUtf8(PathBuf),
    #[error("KEK file {} failed document validation: {source}", path.display())]
    InvalidDocument {
        path: PathBuf,
        source: KekDocumentError,
    },
    #[error("KEK file {} could not be read: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
}

/// Loads and validates a `KekDocument` from an owner-private `0600` regular file
/// inside an owner-private directory, checking descriptors with `O_NOFOLLOW`.
pub fn load_kek_document_from_file(path: &Path) -> Result<KekDocument, KekFileError> {
    let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Err(KekFileError::InvalidPath(path.to_path_buf()));
    };
    let Some(file_name) = path.file_name() else {
        return Err(KekFileError::InvalidPath(path.to_path_buf()));
    };

    let dir_fd = match rustix::fs::open(
        parent,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::LOOP | Errno::NOTDIR) => {
            return Err(KekFileError::UnsafeDirectory(parent.to_path_buf()));
        }
        Err(err) => {
            return Err(KekFileError::Io {
                path: parent.to_path_buf(),
                source: io::Error::from(err),
            });
        }
    };
    let dir_stat = rustix::fs::fstat(&dir_fd).map_err(|err| KekFileError::Io {
        path: parent.to_path_buf(),
        source: io::Error::from(err),
    })?;
    let euid = rustix::process::geteuid().as_raw();
    if FileType::from_raw_mode(dir_stat.st_mode) != FileType::Directory
        || dir_stat.st_uid != euid
        || (dir_stat.st_mode & 0o077) != 0
    {
        return Err(KekFileError::UnsafeDirectory(parent.to_path_buf()));
    }

    let file_fd = match rustix::fs::openat(
        &dir_fd,
        file_name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::LOOP) => return Err(KekFileError::UnsafeFile(path.to_path_buf())),
        Err(err) => {
            return Err(KekFileError::Io {
                path: path.to_path_buf(),
                source: io::Error::from(err),
            });
        }
    };
    let file_stat = rustix::fs::fstat(&file_fd).map_err(|err| KekFileError::Io {
        path: path.to_path_buf(),
        source: io::Error::from(err),
    })?;
    if FileType::from_raw_mode(file_stat.st_mode) != FileType::RegularFile
        || file_stat.st_uid != euid
        || (file_stat.st_mode & 0o777) != PRIVATE_FILE_MODE
    {
        return Err(KekFileError::UnsafeFile(path.to_path_buf()));
    }

    let mut raw = Zeroizing::new(Vec::new());
    File::from(file_fd)
        .take(MAX_KEK_FILE_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|source| KekFileError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    if u64::try_from(raw.len()).unwrap_or(u64::MAX) > MAX_KEK_FILE_BYTES {
        return Err(KekFileError::Oversized(path.to_path_buf()));
    }
    let text = Zeroizing::new(
        String::from_utf8(std::mem::take(&mut *raw))
            .map_err(|_| KekFileError::InvalidUtf8(path.to_path_buf()))?,
    );
    KekDocument::parse_json(&text).map_err(|source| KekFileError::InvalidDocument {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
#[path = "kek_file_test.rs"]
mod tests;
