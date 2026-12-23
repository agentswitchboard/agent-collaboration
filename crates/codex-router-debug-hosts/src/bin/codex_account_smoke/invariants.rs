#![deny(clippy::wildcard_enum_match_arm)]
use sha2::{Digest, Sha256, Sha512};
use std::{
    collections::BTreeMap,
    fs, io,
    io::Read,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
};

type Processes = BTreeMap<u32, (String, String)>;

pub(super) fn routers(output: &str) -> Processes {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let birth = fields.by_ref().take(5).collect::<Vec<_>>().join(" ");
            let command = fields.collect::<Vec<_>>();
            let executable = Path::new(command.first()?).file_name()?;
            if executable != "codex-router" || !matches!(command.get(1), Some(&"host" | &"serve")) {
                return None;
            }
            Some((pid, (birth, command.join(" "))))
        })
        .collect()
}
pub(super) fn verify_processes(before: &Processes, after: &Processes) -> io::Result<()> {
    if before.is_empty()
        || before
            .iter()
            .any(|(pid, identity)| after.get(pid) != Some(identity))
    {
        return Err(io::Error::other("missing or changed Router process"));
    }
    Ok(())
}
fn processes() -> io::Result<Processes> {
    let output = Command::new("ps")
        .args(["-axo", "pid,lstart,command"])
        .env("LC_ALL", "C")
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other("cannot inspect Router process identity"));
    }
    Ok(routers(&String::from_utf8_lossy(&output.stdout)))
}

#[derive(PartialEq, Eq)]
pub(super) struct Fingerprint {
    len: u64,
    mtime: (i64, i64),
    identity: (u64, u64, u64),
    sha256: [u8; 32],
    sha512: [u8; 64],
}
pub(super) fn fingerprint(path: &Path) -> io::Result<Option<Fingerprint>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(io::Error::other("unsafe auth file"));
    }
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed())
        .open(path)?;
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    if (
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
    ) != (
        after.dev(),
        after.ino(),
        after.len(),
        after.mtime(),
        after.mtime_nsec(),
    ) {
        return Err(io::Error::other("auth file changed during capture"));
    }
    Ok(Some(Fingerprint {
        len: meta.len(),
        mtime: (meta.mtime(), meta.mtime_nsec()),
        identity: (meta.dev(), meta.ino(), meta.nlink()),
        sha256: Sha256::digest(&*bytes).into(),
        sha512: Sha512::digest(&*bytes).into(),
    }))
}

pub(super) struct Snapshot {
    routers: Processes,
    auth: Option<Fingerprint>,
}
impl Snapshot {
    #[cfg(test)]
    pub(super) fn for_test(routers: Processes, auth: Option<Fingerprint>) -> Self {
        Self { routers, auth }
    }

    pub fn capture(home: &Path) -> io::Result<Self> {
        let routers = processes()?;
        if routers.is_empty() {
            return Err(io::Error::other("no running Router observed"));
        }
        Ok(Self {
            routers,
            auth: fingerprint(&home.join("auth.json"))?,
        })
    }
    pub fn verify(&self, after: &Self) -> io::Result<usize> {
        verify_processes(&self.routers, &after.routers)?;
        if self.auth != after.auth {
            return Err(io::Error::other("Codex authentication file changed"));
        }
        Ok(self.routers.len())
    }
}

fn normalized(path: &Path) -> io::Result<PathBuf> {
    if path
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(io::Error::other("parent traversal refused"));
    }
    let absolute = std::path::absolute(path)?;
    match absolute.canonicalize() {
        Ok(path) => Ok(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let parent = absolute
                .parent()
                .ok_or_else(|| io::Error::other("missing parent"))?;
            let name = absolute
                .file_name()
                .ok_or_else(|| io::Error::other("invalid directory"))?;
            Ok(parent.canonicalize()?.join(name))
        }
        Err(e) => Err(e),
    }
}
pub(super) fn isolated_root(root: &Path, home: &Path, codex_home: &Path) -> io::Result<PathBuf> {
    let path = normalized(root)?;
    for protected in [
        home.join(".codex-router"),
        home.join(".codex-router-debug"),
        home.join(".codex"),
        codex_home.to_owned(),
    ] {
        let canonical = normalized(&protected)?;
        if path.starts_with(&canonical) || canonical.starts_with(&path) {
            return Err(io::Error::other(
                "state root overlaps a protected directory",
            ));
        }
    }
    if path.try_exists()? {
        if fs::read_dir(&path)?.next().is_some() || path.metadata()?.mode() & 0o7777 != 0o700 {
            return Err(io::Error::other("expected empty 0700 state root"));
        }
    } else {
        fs::DirBuilder::new().mode(0o700).create(&path)?
    }
    Ok(path)
}
