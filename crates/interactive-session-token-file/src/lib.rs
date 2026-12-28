//! The file contract for an admitted interactive session's persistent Hop 1 bearer token.
//!
//! `codex-router session admit` asks the Host to write one token file per admitted
//! interactive chat, and the `agent-collaboration` CLI running inside that chat reads it
//! back. Both sides go through this crate, so the name, the format and the safety checks
//! have one owner:
//!
//! - The file lives at `<router_root>/mcp-tokens/session-<tag>.token`. The
//!   tag is a domain-separated SHA-512 prefix of the exact UTF-8 session ID, so two session IDs
//!   that differ only by case never share a file on a case-insensitive volume, and no
//!   session ID can name a path outside the directory.
//! - `<router_root>` must be an owner-only directory, not a symlink. `mcp-tokens` must be
//!   an owner-only `0700` directory, not a symlink. The token file must be a regular
//!   owner-only `0600` file, not a symlink.
//! - Every check is made on an open descriptor (`openat` with `O_NOFOLLOW`, then `fstat`),
//!   so nothing is followed or changed through a symlink swapped in between checks.
//! - The file holds exactly `sb_mcp_` and 64 lowercase hex characters, with at most one
//!   trailing newline.
//!
//! Managed session tokens and ACP stdio token files live under
//! `<service_directory>/mcp-tokens/`, which the Host sweeps on boot.

use std::{
    fs::File,
    io::{self, Read as _, Write as _},
    os::fd::{AsFd, OwnedFd},
    path::{Path, PathBuf},
};

use rustix::{
    fs::{AtFlags, FileType, Mode, OFlags, RenameFlags},
    io::Errno,
};
use sha2::{Digest as _, Sha512};
use zeroize::Zeroizing;

mod managed;
pub use managed::{
    ManagedSessionTokenFiles, is_managed_temp_file_name, is_managed_token_file_name,
    managed_token_file_name,
};

/// The directory name used by both token stores.
pub const TOKEN_DIRECTORY_NAME: &str = "mcp-tokens";
/// Every Router session bearer token starts with this prefix.
pub const TOKEN_PREFIX: &str = "sb_mcp_";
/// The number of lowercase hex characters after [`TOKEN_PREFIX`].
pub const TOKEN_HEX_LENGTH: usize = 64;

/// The most bytes a token file may hold: the token and one trailing newline.
const MAX_TOKEN_FILE_BYTES: u16 = 256;
const PRIVATE_DIRECTORY_MODE: rustix::fs::RawMode = 0o700;
const PRIVATE_FILE_MODE: rustix::fs::RawMode = 0o600;

/// Why a token file, or a directory above it, cannot be trusted. The token is never
/// included.
#[derive(Debug, thiserror::Error)]
pub enum TokenFileError {
    #[error(
        "the Router root {} must be an owner-only directory owned by this user, not a symlink",
        .0.display()
    )]
    UnsafeRouterRoot(PathBuf),
    #[error(
        "the collaboration service directory {} must be a directory owned by this user, not a symlink",
        .0.display()
    )]
    UnsafeServiceDirectory(PathBuf),
    #[error(
        "the session token directory {} must be an owner-only (0700) directory owned by this user, not a symlink",
        .0.display()
    )]
    UnsafeDirectory(PathBuf),
    #[error(
        "the session token file {} must be a regular owner-only (0600) file owned by this user, not a symlink",
        .0.display()
    )]
    UnsafeFile(PathBuf),
    #[error("the session token file {} does not hold a Router session token", .0.display())]
    InvalidToken(PathBuf),
    #[error("the session token file {} already exists", .0.display())]
    AlreadyExists(PathBuf),
    #[error("the session token file {} could not be read or written: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
}

impl TokenFileError {
    /// The file or directory the refusal is about.
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::UnsafeRouterRoot(path)
            | Self::UnsafeServiceDirectory(path)
            | Self::UnsafeDirectory(path)
            | Self::UnsafeFile(path)
            | Self::InvalidToken(path)
            | Self::AlreadyExists(path)
            | Self::Io { path, .. } => path,
        }
    }

    /// What the operator does about this refusal. Admission never overwrites an existing
    /// token file, so a bad file is removed before admitting again; a bad token directory
    /// or Router root is fixed in place.
    #[must_use]
    pub fn next_step(&self) -> String {
        let path = self.path().display();
        match self {
            Self::UnsafeFile(_) | Self::InvalidToken(_) | Self::AlreadyExists(_) => format!(
                "Remove {path}, then run `codex-router session admit` again to write a new token (it never overwrites an existing file)"
            ),
            Self::UnsafeDirectory(_) => format!(
                "Make {path} a real directory owned by you with mode 0700 (or remove it), then run `codex-router session admit` again"
            ),
            Self::UnsafeRouterRoot(_) => format!(
                "Make {path} a real directory owned by you with no group or other access, then run `codex-router session admit` again"
            ),
            Self::UnsafeServiceDirectory(_) => format!(
                "Make {path} a real directory owned by you before restoring the managed session"
            ),
            Self::Io { .. } => format!(
                "Check {path}; if it is damaged, remove it and run `codex-router session admit` again"
            ),
        }
    }
}

/// Checks that `router_root` is a directory owned by this user with no group or other
/// access, and not a symlink, on an open descriptor. Run it before opening anything the
/// Router keeps in the root, such as `credentials.sqlite`.
pub fn verify_private_router_root(router_root: &Path) -> Result<(), TokenFileError> {
    InteractiveSessionTokenFiles::new(router_root)
        .open_router_root()
        .map(drop)
}

/// `session-<32 lowercase hex characters>.token`.
#[must_use]
pub fn token_file_name(session_id: &str) -> String {
    hashed_token_file_name("session-", session_id)
}

fn hashed_token_file_name(prefix: &str, session_id: &str) -> String {
    let digest = Sha512::new()
        .chain_update(b"switchboard/interactive-session-token-file/v1\0")
        .chain_update(session_id.as_bytes())
        .finalize();
    let mut name = String::with_capacity(prefix.len() + 32 + ".token".len());
    name.push_str(prefix);
    let (tag, _) = digest.split_at(16);
    push_lowercase_hex(tag, &mut name);
    name.push_str(".token");
    name
}

/// Whether `candidate` is exactly a Router session bearer token: `sb_mcp_` and 64
/// lowercase hex characters.
#[must_use]
pub fn is_router_session_token(candidate: &str) -> bool {
    candidate
        .strip_prefix(TOKEN_PREFIX)
        .is_some_and(|hex| is_lowercase_hex(hex, TOKEN_HEX_LENGTH))
}

fn is_lowercase_hex(candidate: &str, length: usize) -> bool {
    candidate.len() == length
        && candidate
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Appends the lowercase hex spelling of `bytes` to `out`.
pub fn push_lowercase_hex(bytes: &[u8], out: &mut String) {
    for byte in bytes {
        for nibble in [byte >> 4, byte & 0x0f] {
            out.push(char::from_digit(u32::from(nibble), 16).unwrap_or('0'));
        }
    }
}

/// The persistent token files under one Router root.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InteractiveSessionTokenFiles {
    router_root: PathBuf,
}

impl InteractiveSessionTokenFiles {
    #[must_use]
    pub fn new(router_root: impl Into<PathBuf>) -> Self {
        Self {
            router_root: router_root.into(),
        }
    }

    #[must_use]
    pub fn router_root(&self) -> &Path {
        &self.router_root
    }

    /// `<router_root>/mcp-tokens`.
    #[must_use]
    pub fn directory(&self) -> PathBuf {
        self.router_root.join(TOKEN_DIRECTORY_NAME)
    }

    /// Where `session_id`'s token file lives.
    #[must_use]
    pub fn path_for(&self, session_id: &str) -> PathBuf {
        self.directory().join(token_file_name(session_id))
    }

    /// Reads `session_id`'s token. `Ok(None)` when the token directory or the file does not
    /// exist; every other doubt about the root, the directory, the file or its content is
    /// an error.
    pub fn read(&self, session_id: &str) -> Result<Option<Zeroizing<String>>, TokenFileError> {
        // No token directory means no session was ever admitted under this root: answer
        // that before judging the root, so a Mac that never admitted a chat is unaffected.
        // Anything that exists is then checked through descriptors below.
        match std::fs::symlink_metadata(self.directory()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Ok(_) | Err(_) => {}
        }
        let root = self.open_router_root()?;
        let Some(directory) =
            open_token_directory(&root, self.directory(), DirectoryOpening::Existing)?
        else {
            return Ok(None);
        };
        read_private_token_file(
            &directory,
            &token_file_name(session_id),
            self.path_for(session_id),
        )
    }

    /// Writes `token` as `session_id`'s token file, creating the private token directory
    /// when it does not exist. Never replaces an existing file: an existing file answers
    /// [`TokenFileError::AlreadyExists`]. A reader never sees a partial token.
    pub fn create(&self, session_id: &str, token: &str) -> Result<(), TokenFileError> {
        let path = self.path_for(session_id);
        if !is_router_session_token(token) {
            return Err(TokenFileError::InvalidToken(path));
        }
        let root = self.open_router_root()?;
        let directory =
            open_token_directory(&root, self.directory(), DirectoryOpening::CreateWhenMissing)?
                .ok_or_else(|| TokenFileError::UnsafeDirectory(self.directory()))?;
        let temporary_name =
            random_file_name(".admit-", ".tmp").map_err(|source| TokenFileError::Io {
                path: path.clone(),
                source,
            })?;
        write_private_file(&directory, &temporary_name, token)
            .map_err(|error| io_error(path.clone(), error))?;
        let renamed = match rustix::fs::renameat_with(
            &directory,
            &temporary_name,
            &directory,
            token_file_name(session_id),
            RenameFlags::NOREPLACE,
        ) {
            Ok(()) => Ok(()),
            Err(Errno::EXIST) => Err(TokenFileError::AlreadyExists(path.clone())),
            Err(error) => Err(io_error(path.clone(), error)),
        };
        if renamed.is_err() {
            let _removed = rustix::fs::unlinkat(&directory, &temporary_name, AtFlags::empty());
            return renamed;
        }
        rustix::fs::fsync(&directory).map_err(|error| io_error(path, error))
    }

    fn open_router_root(&self) -> Result<OwnedFd, TokenFileError> {
        let refused = || TokenFileError::UnsafeRouterRoot(self.router_root.clone());
        let root = match rustix::fs::open(
            &self.router_root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(root) => root,
            Err(Errno::LOOP | Errno::NOTDIR) => return Err(refused()),
            Err(error) => return Err(io_error(self.router_root.clone(), error)),
        };
        let stat =
            rustix::fs::fstat(&root).map_err(|error| io_error(self.router_root.clone(), error))?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::Directory
            || stat.st_uid != rustix::process::geteuid().as_raw()
            || (stat.st_mode & 0o077) != 0
        {
            return Err(refused());
        }
        Ok(root)
    }
}

fn open_token_directory(
    root: &OwnedFd,
    path: PathBuf,
    opening: DirectoryOpening,
) -> Result<Option<OwnedFd>, TokenFileError> {
    let open = || {
        rustix::fs::openat(
            root,
            TOKEN_DIRECTORY_NAME,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
    };
    let directory = match open() {
        Ok(directory) => directory,
        Err(Errno::NOENT) => match opening {
            DirectoryOpening::Existing => return Ok(None),
            DirectoryOpening::CreateWhenMissing => {
                let created = match rustix::fs::mkdirat(root, TOKEN_DIRECTORY_NAME, Mode::RWXU) {
                    Ok(()) => true,
                    Err(Errno::EXIST) => false,
                    Err(error) => return Err(io_error(path, error)),
                };
                let directory = open().map_err(|error| match error {
                    Errno::LOOP | Errno::NOTDIR => TokenFileError::UnsafeDirectory(path.clone()),
                    other => io_error(path.clone(), other),
                })?;
                // The creation mode is narrowed by the umask; set it on the descriptor
                // just opened, never through the pathname.
                if created
                    && is_owned(&directory, FileType::Directory)
                        .map_err(|error| io_error(path.clone(), error))?
                {
                    rustix::fs::fchmod(&directory, Mode::RWXU)
                        .map_err(|error| io_error(path.clone(), error))?;
                }
                directory
            }
        },
        Err(Errno::LOOP | Errno::NOTDIR) => return Err(TokenFileError::UnsafeDirectory(path)),
        Err(error) => return Err(io_error(path, error)),
    };
    if !is_private(&directory, FileType::Directory, PRIVATE_DIRECTORY_MODE)
        .map_err(|error| io_error(path.clone(), error))?
    {
        return Err(TokenFileError::UnsafeDirectory(path));
    }
    Ok(Some(directory))
}

#[derive(Clone, Copy)]
enum DirectoryOpening {
    Existing,
    CreateWhenMissing,
}

/// Whether the open descriptor is the expected kind, owned by this user, with exactly
/// `mode` permission bits.
fn is_private(file: impl AsFd, kind: FileType, mode: rustix::fs::RawMode) -> Result<bool, Errno> {
    let stat = rustix::fs::fstat(file)?;
    Ok(FileType::from_raw_mode(stat.st_mode) == kind
        && stat.st_uid == rustix::process::geteuid().as_raw()
        && (stat.st_mode & 0o7777) == mode)
}

fn is_owned(file: impl AsFd, kind: FileType) -> Result<bool, Errno> {
    let stat = rustix::fs::fstat(file)?;
    Ok(FileType::from_raw_mode(stat.st_mode) == kind
        && stat.st_uid == rustix::process::geteuid().as_raw())
}

fn read_private_token_file(
    directory: &OwnedFd,
    name: &str,
    path: PathBuf,
) -> Result<Option<Zeroizing<String>>, TokenFileError> {
    let file = match rustix::fs::openat(
        directory,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(file) => file,
        Err(Errno::NOENT) => return Ok(None),
        Err(Errno::LOOP) => return Err(TokenFileError::UnsafeFile(path)),
        Err(error) => return Err(io_error(path, error)),
    };
    if !is_private(&file, FileType::RegularFile, PRIVATE_FILE_MODE)
        .map_err(|error| io_error(path.clone(), error))?
    {
        return Err(TokenFileError::UnsafeFile(path));
    }
    let mut raw = Zeroizing::new(Vec::with_capacity(usize::from(MAX_TOKEN_FILE_BYTES)));
    File::from(file)
        .take(u64::from(MAX_TOKEN_FILE_BYTES))
        .read_to_end(&mut raw)
        .map_err(|source| TokenFileError::Io {
            path: path.clone(),
            source,
        })?;
    let text = std::str::from_utf8(&raw).map_err(|_| TokenFileError::InvalidToken(path.clone()))?;
    let token = text.strip_suffix('\n').unwrap_or(text);
    if !is_router_session_token(token) {
        return Err(TokenFileError::InvalidToken(path));
    }
    Ok(Some(Zeroizing::new(token.to_owned())))
}

fn write_private_file(directory: &OwnedFd, name: &str, token: &str) -> Result<(), Errno> {
    let file = rustix::fs::openat(
        directory,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?;
    // The creation mode is narrowed by the umask; set the exact mode on the descriptor.
    let written = rustix::fs::fchmod(&file, Mode::RUSR | Mode::WUSR).and_then(|()| {
        let mut file = File::from(file);
        file.write_all(token.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|error| Errno::from_io_error(&error).unwrap_or(Errno::IO))
    });
    if written.is_err() {
        let _removed = rustix::fs::unlinkat(directory, name, AtFlags::empty());
    }
    written
}

fn random_file_name(prefix: &str, suffix: &str) -> io::Result<String> {
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    let mut name = String::from(prefix);
    push_lowercase_hex(&random, &mut name);
    name.push_str(suffix);
    Ok(name)
}

fn io_error(path: PathBuf, error: Errno) -> TokenFileError {
    TokenFileError::Io {
        path,
        source: io::Error::from(error),
    }
}

#[cfg(test)]
#[path = "lib_test.rs"]
mod tests;
