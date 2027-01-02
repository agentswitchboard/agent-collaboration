use super::{MergeError, Path, PathBuf, io};
use serde::Serialize;
#[cfg(target_os = "linux")]
use std::fs;
#[derive(Debug, Serialize)]
pub struct ActiveHolder {
    pub pid: u32,
    pub command: String,
    pub path: PathBuf,
}
pub(super) fn check(home: &Path, history: &Path) -> Result<(), MergeError> {
    let mut holders = vec![];
    scan(|pid, command, path| {
        if path.starts_with(home) || path == history {
            holders.push(ActiveHolder {
                pid,
                command: command.into(),
                path: path.into(),
            });
        }
    })?;
    if holders.is_empty() {
        Ok(())
    } else {
        Err(MergeError::ActiveHolders { holders })
    }
}
#[cfg(target_os = "linux")]
fn scan(mut visit: impl FnMut(u32, &str, &Path)) -> io::Result<()> {
    fs::read_dir("/proc/self/fd")?;
    for entry in fs::read_dir("/proc")? {
        let dir = entry?.path();
        let Some(pid) = dir
            .file_name()
            .and_then(|n| n.to_str()?.parse::<u32>().ok())
        else {
            continue;
        };
        let inspect = (|| -> io::Result<()> {
            let cmd = fs::read_to_string(dir.join("comm"))?;
            let mut paths = vec![dir.join("cwd")];
            for fd in fs::read_dir(dir.join("fd"))? {
                paths.push(fd?.path());
            }
            for path in paths {
                match fs::read_link(path) {
                    Ok(p) => visit(pid, cmd.trim(), &p),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        })();
        if let Err(error) = inspect {
            // Linux may return ESRCH after discovery when another process exits.
            let exited = error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(3);
            if pid == std::process::id()
                || (!exited && error.kind() != io::ErrorKind::PermissionDenied)
            {
                return Err(error);
            }
        }
    }
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn scan(mut visit: impl FnMut(u32, &str, &Path)) -> io::Result<()> {
    use std::process::Command;
    let id = Command::new("/usr/bin/id").arg("-u").output()?;
    let uid = String::from_utf8(id.stdout)
        .map_err(io::Error::other)?
        .trim()
        .parse::<u32>()
        .map_err(io::Error::other)?;
    let output = Command::new("/usr/sbin/lsof")
        .env_remove("LC_ALL")
        .env("LC_CTYPE", "UTF-8")
        .args(["-nP", "-w", "-u", &uid.to_string(), "-F", "pcn0"])
        .output()?;
    if !id.status.success() || !output.status.success() || !output.stderr.is_empty() {
        return Err(io::Error::other("holder scan failed"));
    }
    let mut pid = None;
    let mut command = "";
    let mut observed = false;
    let fields = String::from_utf8(output.stdout).map_err(io::Error::other)?;
    for field in fields.split('\0') {
        let field = field.trim_start_matches('\n');
        if let Some(value) = field.strip_prefix('p') {
            pid = Some(value.parse::<u32>().map_err(io::Error::other)?);
            command = "";
        } else if let Some(value) = field.strip_prefix('c') {
            command = value;
        } else if let Some(value) = field.strip_prefix('n') {
            let process = pid.ok_or(io::ErrorKind::InvalidData)?;
            observed |= process == std::process::id();
            visit(process, command, Path::new(value));
        }
    }
    if !observed {
        return Err(io::Error::other("incomplete holder scan"));
    }
    Ok(())
}
#[cfg(test)]
#[path = "profile_holders_test.rs"]
mod tests;
