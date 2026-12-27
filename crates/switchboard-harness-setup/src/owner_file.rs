//! Reads and replaces one settings file of the person, whole or not at all.

use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Write as _},
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _},
    path::{Path, PathBuf},
};

/// Why a settings file was left as it is.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum FileProblem {
    #[error("it cannot be read or written: {0}")]
    Io(String),
    #[error("it is not a file of this user")]
    NotOwned,
    #[error("it is a link that leads nowhere")]
    DanglingLink,
    #[error("it is not text")]
    NotText,
    #[error("it has a form that the Router does not know")]
    UnknownForm,
    #[error("a file of the person's own has this name")]
    PersonsOwn,
    #[error("{0}")]
    Program(String),
    #[error("another program kept changing it")]
    KeptChanging,
}

impl From<std::io::Error> for FileProblem {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind().to_string())
    }
}

/// The file that `path` names, over a link. Only a file of this user is read or replaced.
/// `None` where nothing is.
fn target(path: &Path) -> Result<Option<PathBuf>, FileProblem> {
    let target = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(named) if named.is_symlink() => {
            fs::canonicalize(path).map_err(|_| FileProblem::DanglingLink)?
        }
        Ok(_) => path.to_owned(),
    };
    let metadata = fs::metadata(&target)?;
    if !metadata.is_file() || metadata.uid() != rustix::process::geteuid().as_raw() {
        return Err(FileProblem::NotOwned);
    }
    Ok(Some(target))
}

/// The text of the file, or `None` where there is none.
pub fn read(path: &Path) -> Result<Option<String>, FileProblem> {
    let Some(target) = target(path)? else {
        return Ok(None);
    };
    match fs::read(target) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| FileProblem::NotText),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// How often a file that another program changes meanwhile is read again.
const ATTEMPTS: usize = 3;

/// Reads the file and puts there what `change` makes of it: `Some` text, or no file at all.
/// `record` hears of a change before it is made, so that what was added is never unknown.
/// Nothing is written where `change` changes nothing.
pub fn change<T>(
    path: &Path,
    mut change: impl FnMut(Option<&str>) -> Result<(Option<String>, T), FileProblem>,
    mut record: impl FnMut(&T) -> Result<(), FileProblem>,
) -> Result<T, FileProblem> {
    for _ in 0..ATTEMPTS {
        let before = read(path)?;
        let (after, made) = change(before.as_deref())?;
        record(&made)?;
        if after == before || put(path, before.as_deref(), after.as_deref(), || {})? {
            return Ok(made);
        }
    }
    Err(FileProblem::KeptChanging)
}

/// Replaces the file that still says `before`; `false` where it says something else by now.
/// `written` is called when the new file is complete and not yet in its place.
fn put(
    path: &Path,
    before: Option<&str>,
    after: Option<&str>,
    written: impl FnOnce(),
) -> Result<bool, FileProblem> {
    let target = target(path)?;
    let Some(after) = after else {
        if read(path)?.as_deref() != before {
            return Ok(false);
        }
        if target.is_some() {
            // Of a link only the link goes; what it leads to may have other readers.
            fs::remove_file(path)?;
        }
        return Ok(true);
    };
    let place = target.clone().unwrap_or_else(|| path.to_owned());
    let (Some(folder), Some(name)) = (place.parent(), place.file_name()) else {
        return Err(FileProblem::NotOwned);
    };
    fs::create_dir_all(folder)?;
    let mode = match &target {
        Some(target) => fs::metadata(target)?.permissions().mode() & 0o7777,
        None => 0o600,
    };
    let next = folder.join(format!(".{}.switchboard-next", name.to_string_lossy()));
    // Only one of our writers runs at a time. One that was killed left this behind.
    match fs::remove_file(&next) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&next)?;
    let complete = (|| {
        file.write_all(after.as_bytes())?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.sync_all()
    })();
    drop(file);
    written();
    let is_same = complete.is_ok() && read(path)?.as_deref() == before;
    if !is_same {
        fs::remove_file(&next)?;
        complete?;
        return Ok(false);
    }
    fs::rename(&next, &place)?;
    Ok(true)
}

#[cfg(test)]
#[path = "owner_file_test.rs"]
mod tests;
