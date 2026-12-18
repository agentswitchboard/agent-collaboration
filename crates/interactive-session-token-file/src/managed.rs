//! Ephemeral bearer discovery for a managed session.

use std::{
    ffi::OsStr,
    os::{fd::OwnedFd, unix::ffi::OsStrExt as _},
    path::PathBuf,
};

use rustix::{
    fs::{AtFlags, Dir, FileType, Mode, OFlags},
    io::Errno,
};
use zeroize::Zeroizing;

use super::{
    DirectoryOpening, TOKEN_DIRECTORY_NAME, TokenFileError, hashed_token_file_name, io_error,
    is_lowercase_hex, is_owned, is_router_session_token, open_token_directory, random_file_name,
    read_private_token_file, write_private_file,
};

const MANAGED_PREFIX: &str = "managed-";
const MANAGED_TEMP_PREFIX: &str = ".managed-";

/// The managed token filename hashes the exact UTF-8 session ID.
#[must_use]
pub fn managed_token_file_name(session_id: &str) -> String {
    hashed_token_file_name(MANAGED_PREFIX, session_id)
}

/// Whether `name` is an exact managed session token filename.
#[must_use]
pub fn is_managed_token_file_name(name: &OsStr) -> bool {
    matches_file_name(name, MANAGED_PREFIX, 64, ".token")
}

/// Whether `name` is an exact temporary file from a managed token write.
#[must_use]
pub fn is_managed_temp_file_name(name: &OsStr) -> bool {
    matches_file_name(name, MANAGED_TEMP_PREFIX, 32, ".tmp")
}

fn matches_file_name(name: &OsStr, prefix: &str, length: usize, suffix: &str) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(prefix))
        .and_then(|name| name.strip_suffix(suffix))
        .is_some_and(|hex| is_lowercase_hex(hex, length))
}

/// The managed token files under one collaboration service directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManagedSessionTokenFiles {
    service_directory: PathBuf,
}

impl ManagedSessionTokenFiles {
    #[must_use]
    pub fn new(service_directory: impl Into<PathBuf>) -> Self {
        // Drop trailing separators and dot components so they cannot move a symlink
        // out of the final component checked by O_NOFOLLOW.
        let service_directory = service_directory.into().components().collect();
        Self { service_directory }
    }

    #[must_use]
    pub fn directory(&self) -> PathBuf {
        self.service_directory.join(TOKEN_DIRECTORY_NAME)
    }

    #[must_use]
    pub fn path_for(&self, session_id: &str) -> PathBuf {
        self.directory().join(managed_token_file_name(session_id))
    }

    /// Reads the managed bearer, refusing unsafe directory descriptors or token files.
    pub fn read(&self, session_id: &str) -> Result<Option<Zeroizing<String>>, TokenFileError> {
        let Some(directory) = self.open_directory(DirectoryOpening::Existing)? else {
            return Ok(None);
        };
        let name = managed_token_file_name(session_id);
        let path = self.directory().join(&name);
        read_private_token_file(&directory, &name, path)
    }

    /// Writes a complete private bearer and atomically publishes it for the new generation.
    pub fn write_atomic_replace(
        &self,
        session_id: &str,
        token: &str,
    ) -> Result<PathBuf, TokenFileError> {
        let name = managed_token_file_name(session_id);
        let path = self.directory().join(&name);
        if !is_router_session_token(token) {
            return Err(TokenFileError::InvalidToken(path));
        }
        let directory = self.open_or_create_directory()?;
        let temporary_name =
            random_file_name(MANAGED_TEMP_PREFIX, ".tmp").map_err(|source| TokenFileError::Io {
                path: path.clone(),
                source,
            })?;
        write_private_file(&directory, &temporary_name, token)
            .map_err(|error| io_error(path.clone(), error))?;
        if let Err(error) = rustix::fs::renameat(&directory, &temporary_name, &directory, &name) {
            let _removed = rustix::fs::unlinkat(&directory, &temporary_name, AtFlags::empty());
            return Err(io_error(path, error));
        }
        if let Err(error) = rustix::fs::fsync(&directory) {
            let _removed = rustix::fs::unlinkat(&directory, &name, AtFlags::empty());
            return Err(io_error(path, error));
        }
        Ok(path)
    }

    /// Writes the randomly named token passed to a newly opened ACP stdio bridge.
    pub fn write_stdio_token(&self, token: &str) -> Result<PathBuf, TokenFileError> {
        let name = random_file_name("mcp-", ".token").map_err(|source| TokenFileError::Io {
            path: self.directory(),
            source,
        })?;
        let path = self.directory().join(&name);
        if !is_router_session_token(token) {
            return Err(TokenFileError::InvalidToken(path));
        }
        let directory = self.open_or_create_directory()?;
        write_private_file(&directory, &name, token)
            .map_err(|error| io_error(path.clone(), error))?;
        Ok(path)
    }

    /// Unlinks the active generation's file relative to the verified directory.
    pub fn remove(&self, session_id: &str) -> Result<(), TokenFileError> {
        self.remove_file(OsStr::new(&managed_token_file_name(session_id)))
    }

    /// Unlinks an ACP stdio token file by its exact generated filename.
    pub fn remove_stdio_token(&self, name: &OsStr) -> Result<(), TokenFileError> {
        if !matches_file_name(name, "mcp-", 32, ".token") {
            return Err(TokenFileError::UnsafeFile(self.directory().join(name)));
        }
        self.remove_file(name)
    }

    fn remove_file(&self, name: &OsStr) -> Result<(), TokenFileError> {
        let Some(directory) = self.open_directory(DirectoryOpening::Existing)? else {
            return Ok(());
        };
        unlink_file(&directory, name).map_err(|error| io_error(self.directory().join(name), error))
    }

    /// Creates the private directory if needed and removes only stale ephemeral token files.
    /// Call on boot, before any live generation has published a token.
    pub fn sweep_stale_token_files(&self) -> Result<(), TokenFileError> {
        let directory = self.open_or_create_directory()?;
        let entries =
            Dir::read_from(&directory).map_err(|error| io_error(self.directory(), error))?;
        for entry in entries {
            let entry = entry.map_err(|error| io_error(self.directory(), error))?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if entry.file_type() == FileType::RegularFile
                && (matches_file_name(name, "mcp-", 32, ".token")
                    || is_managed_token_file_name(name)
                    || is_managed_temp_file_name(name))
            {
                unlink_file(&directory, name)
                    .map_err(|error| io_error(self.directory().join(name), error))?;
            }
        }
        Ok(())
    }

    /// Removes the verified token directory once it is empty.
    pub fn remove_empty_directory(&self) -> Result<(), TokenFileError> {
        let Some(service) = self.open_service_directory()? else {
            return Ok(());
        };
        let path = self.directory();
        if open_token_directory(&service, path.clone(), DirectoryOpening::Existing)?.is_none() {
            return Ok(());
        }
        match rustix::fs::unlinkat(&service, TOKEN_DIRECTORY_NAME, AtFlags::REMOVEDIR) {
            Ok(()) | Err(Errno::NOENT | Errno::NOTEMPTY) => Ok(()),
            Err(error) => Err(io_error(path, error)),
        }
    }

    fn open_or_create_directory(&self) -> Result<OwnedFd, TokenFileError> {
        self.open_directory(DirectoryOpening::CreateWhenMissing)?
            .ok_or_else(|| io_error(self.service_directory.clone(), Errno::NOENT))
    }

    fn open_directory(&self, opening: DirectoryOpening) -> Result<Option<OwnedFd>, TokenFileError> {
        let Some(service) = self.open_service_directory()? else {
            return Ok(None);
        };
        open_token_directory(&service, self.directory(), opening)
    }

    fn open_service_directory(&self) -> Result<Option<OwnedFd>, TokenFileError> {
        let service = match rustix::fs::open(
            &self.service_directory,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(service) => service,
            Err(Errno::NOENT) => return Ok(None),
            Err(Errno::LOOP | Errno::NOTDIR) => {
                return Err(TokenFileError::UnsafeServiceDirectory(
                    self.service_directory.clone(),
                ));
            }
            Err(error) => return Err(io_error(self.service_directory.clone(), error)),
        };
        if !is_owned(&service, FileType::Directory)
            .map_err(|error| io_error(self.service_directory.clone(), error))?
        {
            return Err(TokenFileError::UnsafeServiceDirectory(
                self.service_directory.clone(),
            ));
        }
        Ok(Some(service))
    }
}

fn unlink_file(directory: &OwnedFd, name: &OsStr) -> Result<(), Errno> {
    match rustix::fs::unlinkat(directory, name, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "managed_test.rs"]
mod tests;
