//! Confirm every database holder before acting on a stuck per-chat worker.
use super::{Error, Path, PathBuf, Result, exists};
use router_clock::RuntimeClock;
use std::{collections::BTreeSet, time::Duration};
use tokio::process::Command;

pub struct ManagedFront {
    pub pid: u32,
    pub retirement: tokio_util::sync::CancellationToken,
    pub executable: PathBuf,
}

fn db_paths(db: &Path) -> [PathBuf; 3] {
    [
        db.to_owned(),
        db.with_extension("db-wal"),
        db.with_extension("db-shm"),
    ]
}

pub async fn open_holders(db: &Path) -> Result<BTreeSet<u32>> {
    scan_holders(db, || Ok(())).await
}

async fn scan_holders(
    db: &Path,
    mut before_scan: impl FnMut() -> Result<()>,
) -> Result<BTreeSet<u32>> {
    for attempt in 0..3 {
        let mut files = Vec::new();
        for path in db_paths(db) {
            if exists(&path)? {
                if !std::fs::symlink_metadata(&path)?.is_file() {
                    return Err(Error::UnsafeProfilePath);
                }
                files.push(path);
            }
        }
        if files.is_empty() {
            return Ok(BTreeSet::new());
        }
        before_scan()?;
        let output = Command::new("/usr/sbin/lsof")
            .args(["-nP", "-t", "--"])
            .args(&files)
            .kill_on_drop(true)
            .output()
            .await?;
        if !output.stderr.is_empty()
            || !(output.status.success()
                || (output.status.code() == Some(1) && output.stdout.is_empty()))
        {
            if attempt < 2
                && files
                    .iter()
                    .any(|path| path != db && matches!(exists(path), Ok(false)))
            {
                continue;
            }
            return Err(Error::File(std::io::Error::other(
                "cannot verify database holders",
            )));
        }
        return String::from_utf8(output.stdout)
            .map_err(|_| Error::UnsafeProfilePath)?
            .lines()
            .map(|line| {
                line.parse::<u32>()
                    .ok()
                    .filter(|p| *p > 1)
                    .ok_or(Error::UnsafeProfilePath)
            })
            .collect();
    }
    Err(Error::File(std::io::Error::other(
        "unstable database sidecars",
    )))
}

async fn verified_worker(front: &ManagedFront, pid: u32, db: &Path) -> Result<bool> {
    if front.retirement.is_cancelled()
        || front.pid <= 1
        || pid <= 1
        || pid == front.pid
        || pid == std::process::id()
    {
        return Ok(false);
    }
    let ps = Command::new("/bin/ps")
        .args(["-ww", "-p", &pid.to_string(), "-o", "ppid=,command="])
        .output()
        .await?;
    let info = String::from_utf8(ps.stdout).map_err(|_| Error::UnsafeProfilePath)?;
    let Some((parent, command)) = info.trim().split_once(char::is_whitespace) else {
        return Ok(false);
    };
    if !ps.status.success()
        || parent.parse::<u32>().ok() != Some(front.pid)
        || !front.executable.is_absolute()
        || front.executable.file_name() != Some(std::ffi::OsStr::new("agy"))
        || !command
            .trim_start()
            .starts_with(&format!("{} acp --worker ", front.executable.display()))
    {
        return Ok(false);
    }
    let files = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-p", &pid.to_string(), "-Fn"])
        .output()
        .await?;
    if !files.status.success() || !files.stderr.is_empty() {
        return Ok(false);
    }
    let file_names = String::from_utf8(files.stdout).map_err(|_| Error::UnsafeProfilePath)?;
    let mut found = false;
    for name in file_names.lines().filter_map(|line| line.strip_prefix('n')) {
        let path = Path::new(name);
        if db_paths(db).contains(&path.to_owned()) {
            found = true;
        } else if name.contains("/conversations/") && name.contains(".db") {
            return Ok(false);
        }
    }
    Ok(found)
}

async fn wait_clear(
    db: &Path,
    clock: &dyn RuntimeClock,
    budget: Duration,
) -> Result<BTreeSet<u32>> {
    let deadline = clock.monotonic_now() + budget;
    loop {
        let holders = open_holders(db).await;
        if holders.as_ref().is_ok_and(BTreeSet::is_empty)
            || clock.monotonic_now() >= deadline
            || matches!(holders, Err(Error::UnsafeProfilePath))
        {
            return holders;
        }
        clock
            .sleep_until(deadline.min(clock.monotonic_now() + Duration::from_millis(100)))
            .await;
    }
}

pub async fn quiesce(
    db: &Path,
    front: Option<&ManagedFront>,
    clock: &dyn RuntimeClock,
    grace: Duration,
) -> Result<bool> {
    let mut holders = wait_clear(db, clock, grace).await?;
    if holders.is_empty() {
        return Ok(true);
    }
    let Some(front) = front else { return Ok(false) };
    let original = holders.clone();
    for signal in ["-TERM", "-KILL"] {
        if !holders.is_subset(&original) {
            return Ok(false);
        }
        for &pid in &holders {
            if !verified_worker(front, pid, db).await? {
                return Ok(false);
            }
        }
        for &pid in &holders {
            if !verified_worker(front, pid, db).await? {
                return Ok(open_holders(db).await?.is_empty());
            }
            let status = Command::new("/bin/kill")
                .args([signal, &pid.to_string()])
                .status()
                .await?;
            if !status.success() {
                return Ok(open_holders(db).await?.is_empty());
            }
        }
        holders = wait_clear(db, clock, Duration::from_millis(500)).await?;
        if holders.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
#[path = "holders_test.rs"]
mod tests;
