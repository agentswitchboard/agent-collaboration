//! Linux exposes an open file's absolute path through the process descriptor directory.
use super::db_paths;
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs, io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

fn chat_paths(db: &Path) -> io::Result<[PathBuf; 3]> {
    let parent = db.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let name = db.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    Ok(db_paths(&parent.canonicalize()?.join(name)))
}

#[derive(Default)]
struct OpenChats {
    target: bool,
    sibling: bool,
}

fn inspect(pid: u32, files: &[PathBuf; 3]) -> io::Result<OpenChats> {
    let mut chats = OpenChats::default();
    for entry in fs::read_dir(format!("/proc/{pid}/fd"))? {
        let target = match fs::read_link(entry?.path()) {
            Ok(path) => path,
            // A descriptor can close between readdir and readlink.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !target.is_absolute() {
            continue;
        }
        let bytes = target.as_os_str().as_bytes();
        let name = OsStr::from_bytes(bytes.strip_suffix(b" (deleted)").unwrap_or(bytes));
        let path = Path::new(name);
        if files.iter().any(|file| file == path) {
            chats.target = true;
        } else if path
            .components()
            .any(|part| part.as_os_str() == "conversations")
            && name.as_bytes().windows(3).any(|part| part == b".db")
        {
            chats.sibling = true;
        }
    }
    Ok(chats)
}

pub(super) fn open_holders(db: &Path) -> io::Result<BTreeSet<u32>> {
    let files = match chat_paths(db) {
        Ok(files) => files,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(error) => return Err(error),
    };
    let mut holders = BTreeSet::new();
    let uid = fs::metadata("/proc/self")?.uid();
    for process in fs::read_dir("/proc")? {
        let process = process?;
        let Some(pid) = process
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        match inspect(pid, &files) {
            Ok(chats) => {
                if chats.target {
                    holders.insert(pid);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            // A private profile is owned by this user. Never treat a denied
            // inspection of one of our own processes as proof it is clear.
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                match process.metadata() {
                    Ok(meta) if meta.uid() != uid => continue,
                    Err(gone) if gone.kind() == io::ErrorKind::NotFound => continue,
                    _ => return Err(error),
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(holders)
}

pub(super) fn holds_only_chat(pid: u32, db: &Path) -> io::Result<bool> {
    let chats = inspect(pid, &chat_paths(db)?)?;
    Ok(chats.target && !chats.sibling)
}
