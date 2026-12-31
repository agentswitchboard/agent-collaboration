//! The file a finished `codex-router central login` replaces, so that a local gateway that
//! paused until the owner signs in tries again at once. It holds a fresh UUIDv7, no secret.

use std::{fs::File, io, io::Write, os::fd::OwnedFd, path::Path};

use rustix::{
    fs::{AtFlags, Mode, OFlags, openat, renameat, unlinkat},
    io::Errno,
};
use uuid::Uuid;

use super::{normalize_router_root, open_broker_directory, open_parent};

pub const PERSON_LOGIN_READY_FILENAME: &str = "person-login-ready";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoginReadyMarkerOutcome {
    Written,
    /// No Router has set up `router_root` yet, so no gateway waits there.
    SkippedMissingBrokerDir,
    /// `router_root` or its `broker` directory is not private to this user, or is a symlink.
    RefusedUnsafeDir,
    IoError,
}

/// Replaces the marker in `router_root`'s existing broker directory. Never creates the
/// directory.
pub fn write_person_login_ready(router_root: &Path, generation: Uuid) -> LoginReadyMarkerOutcome {
    let directory = open_parent(&normalize_router_root(router_root))
        .and_then(|root| open_broker_directory(&root));
    match directory {
        Ok(directory) => match replace_marker(&directory, generation) {
            Ok(()) => LoginReadyMarkerOutcome::Written,
            Err(_) => LoginReadyMarkerOutcome::IoError,
        },
        Err(error) => match Errno::from_io_error(&error) {
            Some(Errno::NOENT) => LoginReadyMarkerOutcome::SkippedMissingBrokerDir,
            Some(Errno::ACCESS | Errno::PERM | Errno::LOOP | Errno::NOTDIR) => {
                LoginReadyMarkerOutcome::RefusedUnsafeDir
            }
            // The ownership and mode check has no error number.
            None if error.kind() == io::ErrorKind::PermissionDenied => {
                LoginReadyMarkerOutcome::RefusedUnsafeDir
            }
            Some(_) | None => LoginReadyMarkerOutcome::IoError,
        },
    }
}

fn replace_marker(directory: &OwnedFd, generation: Uuid) -> io::Result<()> {
    let generation = generation.hyphenated().to_string();
    let unfinished = format!("{PERSON_LOGIN_READY_FILENAME}.{generation}.tmp");
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut file = File::from(openat(
        directory,
        unfinished.as_str(),
        flags,
        Mode::RUSR | Mode::WUSR,
    )?);
    let replaced = file.write_all(generation.as_bytes()).and_then(|()| {
        renameat(
            directory,
            unfinished.as_str(),
            directory,
            PERSON_LOGIN_READY_FILENAME,
        )
        .map_err(io::Error::from)
    });
    if replaced.is_err() {
        let _ = unlinkat(directory, unfinished.as_str(), AtFlags::empty());
    }
    replaced
}

#[cfg(test)]
#[path = "login_ready_marker_test.rs"]
mod tests;
