//! Tells this Mac's gateways, which may have paused until the owner signs in, that a login
//! was just saved: each finished login replaces one file, and a waiting gateway then tries
//! again at once. The file holds a fresh UUIDv7, no secret.

use std::{
    borrow::Cow,
    fs::File,
    io,
    io::Write,
    os::fd::OwnedFd,
    path::{Component, Path},
};

use router_clock::RuntimeClock;
use rustix::{
    fs::{AtFlags, CWD, Mode, OFlags, fstat, openat, renameat, unlinkat},
    io::Errno,
    process::geteuid,
};
use uuid::{NoContext, Timestamp, Uuid};

const STEP: &str = "write_login_ready_marker";
/// The directory in the Router root that holds the broker's sockets.
const BROKER_DIRECTORY: &str = "broker";
const PERSON_LOGIN_READY_FILENAME: &str = "person-login-ready";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LoginReadyMarkerOutcome {
    Written,
    /// No Router has set up the Router root yet, so no gateway waits there.
    SkippedMissingBrokerDir,
    /// The Router root or its broker directory is not private to this user, or is a symlink.
    RefusedUnsafeDir,
    IoError,
}

/// Never fails: the login is saved either way, and a paused gateway also tries again on its
/// own, only later. `router_root` is `None` when this user has no Router directory to find.
pub(super) fn announce_saved_login(router_root: Option<&Path>, clock: &dyn RuntimeClock) {
    let outcome = match router_root {
        Some(router_root) => write_person_login_ready(router_root, fresh_generation(clock)),
        None => LoginReadyMarkerOutcome::SkippedMissingBrokerDir,
    };
    match outcome {
        LoginReadyMarkerOutcome::Written => {
            tracing::info!(
                step = STEP,
                marker_action = "written",
                "gateways were told about the new Central login"
            );
        }
        LoginReadyMarkerOutcome::SkippedMissingBrokerDir => {
            tracing::info!(
                step = STEP,
                marker_action = "skipped_missing_broker_dir",
                "no Router has run here, so no gateway waits for the new Central login"
            );
        }
        LoginReadyMarkerOutcome::RefusedUnsafeDir => {
            tracing::warn!(
                step = STEP,
                marker_action = "refused_unsafe_dir",
                failure_kind = "unsafe_dir",
                "the Router's broker directory is not private, so gateways were not told about the new Central login"
            );
        }
        LoginReadyMarkerOutcome::IoError => {
            tracing::warn!(
                step = STEP,
                marker_action = "io_error",
                failure_kind = "io_error",
                "gateways could not be told about the new Central login"
            );
        }
    }
}

fn fresh_generation(clock: &dyn RuntimeClock) -> Uuid {
    let millis = u64::try_from(clock.now().unix_millis()).unwrap_or_default();
    let nanos = u32::try_from(millis % 1_000).unwrap_or_default() * 1_000_000;
    Uuid::new_v7(Timestamp::from_unix(NoContext, millis / 1_000, nanos))
}

/// Replaces the marker in `router_root`'s existing broker directory. Never creates the
/// directory.
fn write_person_login_ready(router_root: &Path, generation: Uuid) -> LoginReadyMarkerOutcome {
    match open_broker_directory(router_root) {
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

/// Applies the checks the broker makes before it binds its sockets there: no component of the
/// path is a symlink, and the root and the directory are this user's alone.
fn open_broker_directory(router_root: &Path) -> io::Result<OwnedFd> {
    let router_root = expand_system_alias(router_root);
    if !router_root.is_absolute() || router_root.file_name().is_none() {
        return Err(denied());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = openat(CWD, "/", flags, Mode::empty())?;
    for part in router_root.components().skip(1) {
        let Component::Normal(name) = part else {
            return Err(denied());
        };
        directory = openat(&directory, name, flags, Mode::empty())?;
    }
    check_private(&directory)?;
    let broker = openat(&directory, BROKER_DIRECTORY, flags, Mode::empty())?;
    check_private(&broker)?;
    Ok(broker)
}

/// Apple's own aliases are the only symlinks a path may contain.
fn expand_system_alias(path: &Path) -> Cow<'_, Path> {
    #[cfg(target_vendor = "apple")]
    for (alias, directory) in [("/tmp", "/private/tmp"), ("/var", "/private/var")] {
        if let Ok(rest) = path.strip_prefix(alias) {
            return Cow::Owned(Path::new(directory).join(rest));
        }
    }
    Cow::Borrowed(path)
}

fn check_private(directory: &OwnedFd) -> io::Result<()> {
    let stat = fstat(directory)?;
    if stat.st_uid != geteuid().as_raw() || stat.st_mode & 0o777 != 0o700 {
        return Err(denied());
    }
    Ok(())
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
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
