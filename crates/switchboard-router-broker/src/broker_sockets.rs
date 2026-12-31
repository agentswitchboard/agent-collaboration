mod login_ready_marker;

pub use login_ready_marker::{
    LoginReadyMarkerOutcome, PERSON_LOGIN_READY_FILENAME, write_person_login_ready,
};
use rustix::{
    fs::{AtFlags, CWD, FileType, Mode, OFlags, fstat, mkdirat, openat, statat, unlinkat},
    io::{Errno, FdFlags, fcntl_getfd},
    net::{self, AddressFamily, SocketAddrUnix, SocketFlags, SocketType},
    process::geteuid,
};
use std::{
    borrow::Cow,
    io,
    os::fd::OwnedFd,
    path::{Component, Path, PathBuf},
};
use tokio::net::UnixListener;

pub struct BrokerSocketPaths {
    root: PathBuf,
    parent: OwnedFd,
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

fn normalize_router_root(path: &Path) -> Cow<'_, Path> {
    // Expand only Apple's system aliases. The remaining components must pass O_NOFOLLOW.
    #[cfg(target_vendor = "apple")]
    for (alias, directory) in [("/tmp", "/private/tmp"), ("/var", "/private/var")] {
        if let Ok(rest) = path.strip_prefix(alias) {
            return Cow::Owned(Path::new(directory).join(rest));
        }
    }
    Cow::Borrowed(path)
}

fn open_parent(path: &Path) -> io::Result<OwnedFd> {
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(denied());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir = openat(CWD, "/", flags, Mode::empty())?;
    for part in path.components().skip(1) {
        let Component::Normal(name) = part else {
            return Err(denied());
        };
        dir = openat(&dir, name, flags, Mode::empty())?;
    }
    check_private(&dir)?;
    Ok(dir)
}

fn check_private(dir: &OwnedFd) -> io::Result<()> {
    let st = fstat(dir)?;
    if st.st_uid != geteuid().as_raw() || st.st_mode & 0o777 != 0o700 {
        return Err(denied());
    }
    Ok(())
}

fn open_broker_directory(router_root: &OwnedFd) -> io::Result<OwnedFd> {
    let directory = openat(
        router_root,
        "broker",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    check_private(&directory)?;
    Ok(directory)
}

fn stream_socket() -> io::Result<OwnedFd> {
    #[cfg(target_vendor = "apple")]
    let flags = SocketFlags::empty();
    #[cfg(not(target_vendor = "apple"))]
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    let fd = net::socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None)?;
    // Darwin lacks SOCK_CLOEXEC and SOCK_NONBLOCK. Set both before binding or connecting.
    #[cfg(target_vendor = "apple")]
    {
        rustix::io::fcntl_setfd(&fd, FdFlags::CLOEXEC)?;
        rustix::io::ioctl_fionbio(&fd, true)?;
    }
    Ok(fd)
}

fn recover_stale(parent: &OwnedFd, name: &str, address: &SocketAddrUnix) -> io::Result<()> {
    let before = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(before.st_mode) != FileType::Socket
        || before.st_uid != geteuid().as_raw()
    {
        return Err(denied());
    }
    let probe = stream_socket()?;
    if net::connect(&probe, address) != Err(Errno::CONNREFUSED) {
        return Err(io::ErrorKind::AddrInUse.into());
    }
    let after = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if (before.st_dev, before.st_ino) != (after.st_dev, after.st_ino)
        || after.st_uid != geteuid().as_raw()
        || FileType::from_raw_mode(after.st_mode) != FileType::Socket
    {
        return Err(denied());
    }
    unlinkat(parent, name, AtFlags::empty())?;
    Ok(())
}

impl BrokerSocketPaths {
    pub fn for_current_user() -> io::Result<Self> {
        let home = switchboard_local_peer_auth::current_user_home().map_err(|_| denied())?;
        Self::for_router_root(&home.join(if cfg!(debug_assertions) {
            ".codex-router-debug"
        } else {
            ".codex-router"
        }))
    }
    pub fn for_router_root(router_root: &Path) -> io::Result<Self> {
        let router_root = normalize_router_root(router_root);
        let base = open_parent(&router_root)?;
        match mkdirat(&base, "broker", Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => (),
            Err(error) => return Err(error.into()),
        }
        let parent = open_broker_directory(&base)?;
        Ok(Self {
            root: router_root.join("broker"),
            parent,
        })
    }

    pub fn mcp_session(&self) -> PathBuf {
        self.root.join("mcp-session.sock")
    }

    #[cfg(any(test, feature = "fixture-broker"))]
    pub fn fixture(path: &Path) -> io::Result<Self> {
        let parent = open_parent(path)?;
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

    /// The file that each finished login replaces.
    pub fn person_login_ready(&self) -> PathBuf {
        self.root.join(PERSON_LOGIN_READY_FILENAME)
    }

    pub(crate) fn bind(&self, name: &'static str) -> io::Result<BoundSocket> {
        let parent = open_parent(&self.root)?;
        let current = fstat(&parent)?;
        let expected = fstat(&self.parent)?;
        if (current.st_dev, current.st_ino) != (expected.st_dev, expected.st_ino) {
            return Err(denied());
        }
        let path = self.root.join(name);
        // Serialize stale probes with bind/listen across competing broker processes.
        rustix::fs::flock(
            &parent,
            rustix::fs::FlockOperation::NonBlockingLockExclusive,
        )?;
        let address = SocketAddrUnix::new(&path)?;
        let fd = stream_socket()?;
        #[cfg(target_os = "linux")]
        rustix::fs::fchmod(&fd, Mode::RUSR | Mode::WUSR)?;
        match net::bind(&fd, &address) {
            Ok(()) => (),
            Err(Errno::ADDRINUSE) => {
                recover_stale(&parent, name, &address)?;
                net::bind(&fd, &address)?;
            }
            Err(error) => return Err(error.into()),
        }
        let st = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(st.st_mode) != FileType::Socket
            || st.st_uid != geteuid().as_raw()
        {
            return Err(denied());
        }
        net::listen(&fd, 128)?;
        let listener = UnixListener::from_std(std::os::unix::net::UnixListener::from(fd))?;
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
        rustix::fs::flock(&bound.parent, rustix::fs::FlockOperation::Unlock)?;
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

#[cfg(test)]
#[path = "broker_sockets_test.rs"]
mod tests;
