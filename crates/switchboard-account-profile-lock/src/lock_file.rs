//! The lock file in an account's own folder. It serializes every process that changes
//! that folder: the Host, the CLI and an agent program's own sign-in.
use rustix::{
    fs::{FlockOperation, Mode, OFlags, flock, openat},
    io::Errno,
};
use std::{fs::File, os::unix::fs::MetadataExt};

const PROFILE_LOCK: &str = "profile.lock";

#[derive(Debug, thiserror::Error)]
pub enum ProfileLockFileError {
    #[error("the profile lock is not a private file of this user")]
    Unsafe,
    #[error("another process holds the profile lock")]
    Busy,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Take the lock in an already verified account folder. Dropping the file releases it.
/// The lock file is no link, has one name and mode 0600, and belongs to this user.
pub fn try_lock_profile_folder(folder: &File) -> Result<File, ProfileLockFileError> {
    let flags =
        OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDWR | OFlags::NONBLOCK | OFlags::CREATE;
    let file = File::from(
        openat(folder, PROFILE_LOCK, flags, Mode::RUSR | Mode::WUSR)
            .map_err(|_| ProfileLockFileError::Unsafe)?,
    );
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.mode() & 0o7777 != 0o600
        || meta.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(ProfileLockFileError::Unsafe);
    }
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(file),
        Err(Errno::WOULDBLOCK) => Err(ProfileLockFileError::Busy),
        Err(error) => Err(ProfileLockFileError::Io(error.into())),
    }
}

#[cfg(test)]
#[path = "lock_file_test.rs"]
mod tests;
