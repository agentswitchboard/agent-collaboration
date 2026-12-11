//! The cross-process lock that lets one process at a time spend the saved refresh token.

use std::{
    fs::{DirBuilder, File, OpenOptions},
    io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
};

use router_clock::{ClockInstant, RuntimeClock, timeout_at};

use crate::{FleetCredentialError, PersonLinkError};

/// Holds the exclusive `flock` while alive. Dropping it, or the process dying, releases it.
pub(crate) struct RefreshLockGuard {
    _locked: File,
}

/// Waits for the item's refresh lock until `deadline`. The lock file stays empty.
pub(crate) async fn acquire_refresh_lock(
    path: &Path,
    clock: &dyn RuntimeClock,
    deadline: ClockInstant,
) -> Result<RefreshLockGuard, PersonLinkError> {
    if clock.monotonic_now() >= deadline {
        return Err(PersonLinkError::Deadline);
    }
    let path = path.to_owned();
    // A wait abandoned at the deadline keeps its blocking thread; that thread
    // drops the file, and with it the lock, as soon as its `flock` returns.
    let locking = tokio::task::spawn_blocking(move || open_and_lock(&path));
    match timeout_at(clock, deadline, locking).await {
        Err(_) => Err(PersonLinkError::Deadline),
        Ok(Ok(Ok(locked))) => Ok(RefreshLockGuard { _locked: locked }),
        Ok(Ok(Err(_)) | Err(_)) => Err(FleetCredentialError::RefreshLock.into()),
    }
}

fn open_and_lock(path: &Path) -> io::Result<File> {
    let file = open_lock_file(path)?;
    file.lock()?;
    Ok(file)
}

fn open_lock_file(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent().filter(|parent| !parent.exists()) {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
}

#[cfg(test)]
#[path = "refresh_lock_test.rs"]
mod tests;
