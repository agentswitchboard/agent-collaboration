//! A Router session's scratch folder, `<router root>/scratch/<scope>`, and the
//! files that coordinate its use across programs (R17).
//!
//! Scratch folders are created by whichever program creates the session (the
//! Host or another client), so the Host's memory alone cannot coordinate
//! creating and removing them. Each scope has a lock file,
//! `scratch/.locks/<scope>.lock`: creating or opening a scope holds it shared
//! for the moment of creation and the use stamp; the Host's sweep holds it
//! exclusive, without waiting, while it rechecks and renames a folder away.
//! Use is recorded in the folder itself by touching `.last-used`, so the
//! folder's newest change covers use as well as writes and survives restarts.

use sha2::{Digest, Sha512};
use std::{
    fs::{DirBuilder, File, OpenOptions},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::SystemTime,
};

/// Folder under the Router root that holds every scratch scope.
pub const SCRATCH_DIRECTORY_NAME: &str = "scratch";
pub const SESSION_TEMP_DIRECTORY_NAME: &str = "t";
pub const SCRATCH_REMOVAL_PREFIX: &str = ".removing-";

#[must_use]
pub fn router_session_temp_root(router_root: &Path) -> PathBuf {
    router_root.join(SESSION_TEMP_DIRECTORY_NAME)
}

#[must_use]
pub fn session_temp_dir_name(scope: &str) -> String {
    format!("{:x}", Sha512::digest(scope.as_bytes()))
        .chars()
        .take(12)
        .collect()
}

fn paired_root(scratch_root: &Path) -> Option<PathBuf> {
    let root = scratch_root.parent()?;
    (scratch_root.ends_with(SCRATCH_DIRECTORY_NAME)
        && root.is_absolute()
        && root.parent().is_some())
    .then(|| router_session_temp_root(root))
}

#[must_use]
pub fn session_temp_dir_for_scratch(folder: &Path) -> Option<PathBuf> {
    let (root, scope) = scope_parts(folder).ok()?;
    Some(paired_root(root)?.join(session_temp_dir_name(scope)))
}

// Sweeping requires ownership and a real directory. Only granting the path
// for another session requires restoring its privacy first.
fn owned_temp_metadata(path: &Path, uid: u32) -> io::Result<std::fs::Metadata> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != uid {
        return Err(io::Error::other("unsafe session temporary directory"));
    }
    Ok(meta)
}

fn ensure_private_directory(path: &Path) -> io::Result<()> {
    if let Err(error) = DirBuilder::new().mode(0o700).create(path)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    let uid = crate::current_effective_uid();
    if owned_temp_metadata(path, uid)?.mode() & 0o077 != 0 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
        if owned_temp_metadata(path, uid)?.mode() & 0o077 != 0 {
            return Err(io::Error::other(
                "session temporary directory is not private",
            ));
        }
    }
    Ok(())
}

fn prepare_temp_locked(folder: &Path) -> io::Result<()> {
    if let Some(temp) = session_temp_dir_for_scratch(folder)
        && let Some(root) = temp.parent()
    {
        ensure_private_directory(root)?;
        ensure_private_directory(&temp)?;
    }
    Ok(())
}

/// Upgrade a recorded scope under the same lock as creation and expiry.
pub fn prepare_session_temp(folder: &Path) -> io::Result<()> {
    if session_temp_dir_for_scratch(folder).is_none() {
        return Ok(());
    }
    let (scratch_root, scope) = scope_parts(folder)?;
    let lock = open_scope_lock(scratch_root, scope)?;
    lock.lock_shared()?;
    prepare_temp_locked(folder)
}

pub fn checked_temp_root(scratch_root: &Path) -> io::Result<Option<PathBuf>> {
    let Some(root) = paired_root(scratch_root) else {
        return Ok(None);
    };
    match owned_temp_metadata(&root, crate::current_effective_uid()) {
        Ok(_) => Ok(Some(root)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn existing_temp(folder: &Path) -> io::Result<Option<PathBuf>> {
    let (scratch_root, scope) = scope_parts(folder)?;
    let Some(root) = checked_temp_root(scratch_root)? else {
        return Ok(None);
    };
    let temp = root.join(session_temp_dir_name(scope));
    match owned_temp_metadata(&temp, crate::current_effective_uid()) {
        Ok(_) => Ok(Some(temp)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn scope_pair_last_change(folder: &Path) -> io::Result<SystemTime> {
    let scratch = scratch_scope_last_change(folder)?;
    match existing_temp(folder)? {
        Some(temp) => Ok(scratch.max(scratch_scope_last_change(&temp)?)),
        None => Ok(scratch),
    }
}

/// Hide temp first. If interrupted, scratch is still discoverable and the
/// next pass can reclaim the detached temporary tree independently.
pub(crate) fn rename_scope_pair(
    _lock: &ScratchScopeExclusiveLock,
    folder: &Path,
    hidden: &Path,
) -> io::Result<Option<PathBuf>> {
    let mut detached = None;
    if let Some(temp) = existing_temp(folder)? {
        let name = hidden
            .file_name()
            .ok_or_else(|| io::Error::other("invalid removal name"))?;
        let target = temp.with_file_name(name);
        std::fs::rename(temp, &target)?;
        detached = Some(target);
    }
    std::fs::rename(folder, hidden)?;
    Ok(detached)
}

/// Release the scope after both renames. A failed temp deletion must still
/// leave the sweep free to remove and report the detached scratch folder.
pub fn remove_scope_pair(
    lock: ScratchScopeExclusiveLock,
    folder: &Path,
    hidden: &Path,
    report_temp_error: impl FnOnce(io::Error),
) -> io::Result<()> {
    let renamed = rename_scope_pair(&lock, folder, hidden);
    drop(lock);
    if let Some(temp) = renamed?
        && let Err(error) = remove_owned_temp_tree(&temp)
    {
        report_temp_error(error);
    }
    std::fs::remove_dir_all(hidden)
}

fn remove_owned_temp_tree(path: &Path) -> io::Result<()> {
    use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, open, openat, statat};
    let uid = crate::current_effective_uid();
    owned_temp_metadata(path, uid)?;
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::RDONLY | OFlags::CLOEXEC;
    // Repair only the directories we opened, even if a child is replaced by a link.
    let prepare = |folder: File| -> io::Result<Dir> {
        let metadata = folder.metadata()?;
        if metadata.uid() != uid {
            return Err(io::Error::other("foreign session temporary directory"));
        }
        if metadata.mode() & 0o7777 != 0o700 {
            folder.set_permissions(std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(Dir::new(folder)?)
    };
    let mut stack = vec![prepare(open(path, flags, Mode::empty())?.into())?];
    while let Some(folder) = stack.last_mut() {
        let Some(entry) = folder.next().transpose()? else {
            stack.pop();
            continue;
        };
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        let stat = statat(folder.fd()?, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
            let child = openat(folder.fd()?, name, flags, Mode::empty())?;
            stack.push(prepare(child.into())?);
        }
    }
    std::fs::remove_dir_all(path)
}

pub fn remove_detached_temp(scratch_root: &Path) -> io::Result<()> {
    let mut first_error = None;
    if let Some(root) = checked_temp_root(scratch_root)? {
        for entry in std::fs::read_dir(root)? {
            let result = entry.and_then(|entry| {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(SCRATCH_REMOVAL_PREFIX)
                    && entry.file_type()?.is_dir()
                {
                    remove_owned_temp_tree(&entry.path())?;
                }
                Ok(())
            });
            if let Err(error) = result {
                first_error.get_or_insert(error);
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Marker touched whenever a scope is created, opened or closed.
pub const SCRATCH_LAST_USED_FILE_NAME: &str = ".last-used";
/// Folder under the scratch root that holds one lock file per scope.
const SCRATCH_LOCKS_DIRECTORY_NAME: &str = ".locks";

/// `<router root>/scratch`.
#[must_use]
pub fn router_scratch_root(router_root: &Path) -> PathBuf {
    router_root.join(SCRATCH_DIRECTORY_NAME)
}

/// Creates the scope folder if it is missing (owner-private) and records a use
/// now, holding the scope's lock shared so a sweep can never remove it midway. A
/// sweep that already renamed the folder away leaves a fresh one to be created.
pub fn prepare_scratch_scope(scope_folder: &Path) -> io::Result<()> {
    prepare_scratch_scope_used_at(scope_folder, SystemTime::now())
}

/// [`prepare_scratch_scope`], recording the use at `used_at`: the Host's sweep
/// records an open session's use at the time its own clock judged the folder by.
pub fn prepare_scratch_scope_used_at(scope_folder: &Path, used_at: SystemTime) -> io::Result<()> {
    let (scratch_root, scope) = scope_parts(scope_folder)?;
    let lock = open_scope_lock(scratch_root, scope)?;
    lock.lock_shared()?;
    #[cfg(feature = "test-support")]
    crate::scratch_scope_test_support::creator_holds_scope_lock(scope_folder);
    create_private_folder(scope_folder)?;
    prepare_temp_locked(scope_folder)?;
    record_scope_use(scope_folder, used_at)
}

/// The exclusive hold a sweep takes on one scope; released on drop.
#[derive(Debug)]
pub struct ScratchScopeExclusiveLock {
    _lock: File,
}

/// Takes the scope's lock exclusively without waiting. `Ok(None)` means a
/// creator or opener holds it now, so the sweep skips this scope.
pub fn try_lock_scratch_scope_exclusively(
    scratch_root: &Path,
    scope: &str,
) -> io::Result<Option<ScratchScopeExclusiveLock>> {
    let lock = open_scope_lock(scratch_root, scope)?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(ScratchScopeExclusiveLock { _lock: lock })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

/// The newest modification time of the folder and everything inside it,
/// without following symbolic links. Any entry that cannot be read makes the
/// whole answer an error, so a folder whose use is unknown is never removed.
pub fn scratch_scope_last_change(scope_folder: &Path) -> io::Result<SystemTime> {
    let metadata = std::fs::symlink_metadata(scope_folder)?;
    let mut newest = metadata.modified()?;
    if metadata.is_dir() {
        for entry in std::fs::read_dir(scope_folder)? {
            let changed = scratch_scope_last_change(&entry?.path())?;
            newest = newest.max(changed);
        }
    }
    Ok(newest)
}

fn record_scope_use(scope_folder: &Path, used_at: SystemTime) -> io::Result<()> {
    let marker = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(scope_folder.join(SCRATCH_LAST_USED_FILE_NAME))?;
    marker.set_modified(used_at)
}

fn open_scope_lock(scratch_root: &Path, scope: &str) -> io::Result<File> {
    let locks = scratch_root.join(SCRATCH_LOCKS_DIRECTORY_NAME);
    create_private_folder(&locks)?;
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(locks.join(format!("{scope}.lock")))
}

fn create_private_folder(folder: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    let metadata = std::fs::symlink_metadata(folder)?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::other("scratch folder is not owner-private"));
    }
    Ok(())
}

fn scope_parts(scope_folder: &Path) -> io::Result<(&Path, &str)> {
    let scope = scope_folder
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && !name.starts_with('.'))
        .ok_or_else(|| io::Error::other("scratch scope folder has no usable name"))?;
    let scratch_root = scope_folder
        .parent()
        .ok_or_else(|| io::Error::other("scratch scope folder has no scratch root"))?;
    Ok((scratch_root, scope))
}

#[cfg(test)]
#[path = "router_scratch_scopes_test.rs"]
mod tests;
