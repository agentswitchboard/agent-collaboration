use rustix::{
    fs::{AtFlags, CWD, FileType, Mode, OFlags, fstat, mkdirat, openat, statat, unlinkat},
    io::{Errno, FdFlags, fcntl_getfd},
    process::{geteuid, umask},
};
use std::{
    io,
    os::fd::OwnedFd,
    path::{Component, Path, PathBuf},
    sync::{Mutex, PoisonError},
};
use tokio::net::UnixListener;

pub struct BrokerSocketPaths {
    root: PathBuf,
    parent: OwnedFd,
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

fn open_parent(path: &Path, create: bool) -> io::Result<OwnedFd> {
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(denied());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir = openat(CWD, "/", flags, Mode::empty())?;
    let mut private = false;
    let mut parts = path.components().skip(1).peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(denied());
        };
        private |= name == ".codex-router" || parts.peek().is_none();
        if private && create {
            match mkdirat(&dir, name, Mode::RWXU) {
                Ok(()) | Err(Errno::EXIST) => (),
                Err(e) => return Err(e.into()),
            }
        }
        dir = openat(&dir, name, flags, Mode::empty())?;
        let stat = fstat(&dir)?;
        if private && (stat.st_uid != geteuid().as_raw() || stat.st_mode & 0o777 != 0o700) {
            return Err(denied());
        }
    }
    Ok(dir)
}

impl BrokerSocketPaths {
    pub fn for_current_user() -> io::Result<Self> {
        let home = switchboard_local_peer_auth::current_user_home().map_err(|_| denied())?;
        let root = home.join(".codex-router").join(if cfg!(debug_assertions) {
            "broker-debug"
        } else {
            "broker"
        });
        let parent = open_parent(&root, true)?;
        Ok(Self { root, parent })
    }

    #[cfg(any(test, feature = "fixture-broker"))]
    pub fn fixture(path: &Path) -> io::Result<Self> {
        let parent = open_parent(path, false)?;
        Ok(Self {
            root: path.to_owned(),
            parent,
        })
    }

    pub fn mint(&self) -> PathBuf {
        self.root.join("mint.sock")
    }
    pub fn broker(&self) -> PathBuf {
        self.root.join("broker.sock")
    }

    pub(crate) fn bind(&self, name: &'static str) -> io::Result<BoundSocket> {
        let parent = open_parent(&self.root, false)?;
        let current = fstat(&parent)?;
        let expected = fstat(&self.parent)?;
        if (current.st_dev, current.st_ino) != (expected.st_dev, expected.st_ino) {
            return Err(denied());
        }
        let path = self.root.join(name);
        // umask is process-wide. Serialize both binds and restore it before any await.
        static BIND: Mutex<()> = Mutex::new(());
        let listener = {
            let _lock = BIND.lock().unwrap_or_else(PoisonError::into_inner);
            // Linux rustix cannot chmodat with NOFOLLOW. Mask the socket execute
            // bit at creation too, so no path-following chmod is ever needed.
            let mask = if cfg!(target_os = "linux") {
                0o177
            } else {
                0o077
            };
            let old = umask(Mode::from_raw_mode(mask));
            let result = UnixListener::bind(path);
            umask(old);
            result?
        };
        let st = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(st.st_mode) != FileType::Socket
            || st.st_uid != geteuid().as_raw()
        {
            return Err(denied());
        }
        let bound = BoundSocket {
            parent,
            name,
            listener,
            inode: st.st_ino,
        };
        #[cfg(not(target_os = "linux"))]
        rustix::fs::chmodat(
            &bound.parent,
            name,
            Mode::RUSR | Mode::WUSR,
            AtFlags::SYMLINK_NOFOLLOW,
        )?;
        let after = statat(&bound.parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if after.st_ino != st.st_ino
            || after.st_mode & 0o777 != 0o600
            || !fcntl_getfd(&bound.listener)?.contains(FdFlags::CLOEXEC)
        {
            return Err(denied());
        }
        Ok(bound)
    }
}

pub(crate) struct BoundSocket {
    parent: OwnedFd,
    name: &'static str,
    pub(crate) listener: UnixListener,
    inode: u64,
}

impl Drop for BoundSocket {
    fn drop(&mut self) {
        if let Ok(st) = statat(&self.parent, self.name, AtFlags::SYMLINK_NOFOLLOW)
            && st.st_ino == self.inode
            && FileType::from_raw_mode(st.st_mode) == FileType::Socket
        {
            let _ = unlinkat(&self.parent, self.name, AtFlags::empty());
        }
    }
}
