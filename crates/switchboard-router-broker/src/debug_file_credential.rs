//! Debug-only storage for a single isolated broker's Fleet login.
#![cfg(any(target_os = "macos", test))]

use central_person_link_client::{FleetCredentialError, FleetCredentialStore};
use rustix::{
    fs::{
        AtFlags, CWD, FileType, FlockOperation, Mode, OFlags, Stat, flock, fstat, openat, renameat,
        statat, unlinkat,
    },
    io::Errno,
    process::geteuid,
};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::OwnedFd,
    path::{Component, Path, PathBuf},
};
use zeroize::Zeroizing;

pub(crate) const DEBUG_FLEET_CREDENTIAL_FILE: &str = "debug-fleet-credential.json";
const DEBUG_REFRESH_LOCK_FILE: &str = "debug-central-login.lock";
const MAX_CREDENTIAL_BYTES: usize = 64 * 1024;

pub(crate) enum DebugCredentialLookup {
    Absent,
    Ready(DebugFileFleetCredentialStore),
    Rejected,
}

pub(crate) struct DebugFileFleetCredentialStore {
    root: PathBuf,
    lock_path: PathBuf,
}

fn normalize_router_root(root: &Path) -> PathBuf {
    #[cfg(target_vendor = "apple")]
    for (alias, directory) in [("/tmp", "/private/tmp"), ("/var", "/private/var")] {
        if let Ok(rest) = root.strip_prefix(alias) {
            return Path::new(directory).join(rest);
        }
    }
    root.to_owned()
}

fn open_private_root(root: &Path) -> rustix::io::Result<OwnedFd> {
    // Validate the entire path before a missing ancestor can be classified as absence.
    if !root.is_absolute() || root.file_name().is_none() || root.components().skip(1).any(|part| {
        !matches!(part, Component::Normal(name) if !name.eq_ignore_ascii_case(".codex-router"))
    }) {
        return Err(Errno::ACCESS);
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir = openat(CWD, "/", flags, Mode::empty())?;
    for name in root.iter().skip(1) {
        dir = openat(&dir, name, flags, Mode::empty())?;
    }
    let stat = fstat(&dir)?;
    if stat.st_uid != geteuid().as_raw() || stat.st_mode & 0o777 != 0o700 {
        return Err(Errno::ACCESS);
    }
    Ok(dir)
}

fn valid_credential_file(stat: &Stat) -> bool {
    FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
        && stat.st_uid == geteuid().as_raw()
        && stat.st_mode & 0o777 == 0o600
        && usize::try_from(stat.st_size).is_ok_and(|size| size <= MAX_CREDENTIAL_BYTES)
}

impl DebugFileFleetCredentialStore {
    pub(crate) fn try_for_isolated_root(root: &Path) -> DebugCredentialLookup {
        let root = normalize_router_root(root);
        match open_private_root(&root)
            .and_then(|dir| statat(&dir, DEBUG_FLEET_CREDENTIAL_FILE, AtFlags::SYMLINK_NOFOLLOW))
        {
            Err(Errno::NOENT) => DebugCredentialLookup::Absent,
            Ok(stat) if valid_credential_file(&stat) => DebugCredentialLookup::Ready(Self {
                lock_path: root.join(DEBUG_REFRESH_LOCK_FILE),
                root,
            }),
            Ok(_) | Err(_) => DebugCredentialLookup::Rejected,
        }
    }
}

fn load_from(dir: &OwnedFd) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    // A FIFO substituted after lookup must not block the open before fstat.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let fd = match openat(dir, DEBUG_FLEET_CREDENTIAL_FILE, flags, Mode::empty()) {
        Err(Errno::NOENT) => return Ok(None),
        result => result?,
    };
    if !valid_credential_file(&fstat(&fd)?) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let limit = MAX_CREDENTIAL_BYTES + 1;
    let mut bytes = Zeroizing::new(Vec::with_capacity(limit));
    File::from(fd).take(limit as u64).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CREDENTIAL_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}

fn replace_item(dir: &OwnedFd, replacement: &[u8]) -> io::Result<()> {
    let name = format!("debug-fleet-credential.{}.tmp", uuid::Uuid::now_v7());
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut file = File::from(openat(dir, name.as_str(), flags, Mode::RUSR | Mode::WUSR)?);
    let result = (|| -> io::Result<()> {
        if !valid_credential_file(&fstat(&file)?) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        file.write_all(replacement)?;
        file.sync_all()?;
        renameat(dir, name.as_str(), dir, DEBUG_FLEET_CREDENTIAL_FILE)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = unlinkat(dir, name.as_str(), AtFlags::empty());
    }
    result
}

impl FleetCredentialStore for DebugFileFleetCredentialStore {
    fn refresh_lock_path(&self) -> &Path {
        &self.lock_path
    }

    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, FleetCredentialError> {
        let dir = open_private_root(&self.root).map_err(|_| FleetCredentialError::Read)?;
        load_from(&dir).map_err(|_| FleetCredentialError::Read)
    }

    fn compare_and_save(
        &self,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), FleetCredentialError> {
        if replacement.len() > MAX_CREDENTIAL_BYTES {
            return Err(FleetCredentialError::Save);
        }
        let dir = open_private_root(&self.root).map_err(|_| FleetCredentialError::Save)?;
        // The caller may already hold the refresh lock. Serialize this comparison and
        // rename on the directory, whose inode survives replacing the item.
        flock(&dir, FlockOperation::LockExclusive).map_err(|_| FleetCredentialError::Save)?;
        let current = load_from(&dir).map_err(|_| FleetCredentialError::Save)?;
        if current.as_ref().map(|bytes| bytes.as_slice()) != expected {
            return Err(FleetCredentialError::Changed);
        }
        replace_item(&dir, replacement).map_err(|_| FleetCredentialError::Save)
    }
}

#[cfg(test)]
#[path = "debug_file_credential_test.rs"]
mod tests;
