//! Reads and replaces one settings file of the person, whole or not at all.

use crate::stop_point::step;
use serde::{Deserialize, Serialize};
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

/// What tells, after a kill, whether a change was made. It is there from before the change is
/// written down until after that is settled.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "path")]
pub enum Trace {
    /// The new file is here until it takes its place.
    UntilMade(PathBuf),
    /// The old file is here once it was taken away.
    OnceMade(PathBuf),
}

impl Trace {
    pub fn is_made(&self) -> Result<bool, FileProblem> {
        let (path, means_made) = match self {
            Self::UntilMade(path) => (path, false),
            Self::OnceMade(path) => (path, true),
        };
        match fs::symlink_metadata(path) {
            Ok(_) => Ok(means_made),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(!means_made),
            Err(error) => Err(error.into()),
        }
    }

    pub fn clear(&self) -> Result<(), FileProblem> {
        let (Self::UntilMade(path) | Self::OnceMade(path)) = self;
        clear(path)
    }
}

/// Who writes down what is made of a file. Whatever is in the file stands there at every
/// moment, also when the program ends between two steps.
pub trait ChangeLog<T> {
    /// `made` comes next, and `trace` tells whether it came. What was before still counts.
    fn intend(&mut self, made: &T, trace: &Trace) -> Result<(), FileProblem>;
    /// It was made, or `None` where the file is as before.
    fn settle(&mut self, made: Option<&T>) -> Result<(), FileProblem>;
}

/// For the Router's own files, which need no record.
struct Unlogged;

impl ChangeLog<()> for Unlogged {
    fn intend(&mut self, (): &(), _: &Trace) -> Result<(), FileProblem> {
        Ok(())
    }
    fn settle(&mut self, _: Option<&()>) -> Result<(), FileProblem> {
        Ok(())
    }
}

/// Puts `text` there, whatever was there before.
pub fn write(path: &Path, text: &str) -> Result<(), FileProblem> {
    change(path, |_| Ok((Some(text.to_owned()), ())), &mut Unlogged)
}

/// How often a file that another program changes meanwhile is read again.
const ATTEMPTS: usize = 3;

/// Reads the file and puts there what `change` makes of it: `Some` text, or no file at all.
/// Nothing is written where `change` changes nothing.
pub fn change<T>(
    path: &Path,
    mut change: impl FnMut(Option<&str>) -> Result<(Option<String>, T), FileProblem>,
    log: &mut impl ChangeLog<T>,
) -> Result<T, FileProblem> {
    for _ in 0..ATTEMPTS {
        let before = read(path)?;
        let (after, made) = change(before.as_deref())?;
        if after == before {
            log.settle(Some(&made))?;
            return Ok(made);
        }
        if put(path, before.as_deref(), after.as_deref(), &made, log)? {
            return Ok(made);
        }
    }
    Err(FileProblem::KeptChanging)
}

fn clear(path: &Path) -> Result<(), FileProblem> {
    step()?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Replaces the file that still says `before`; `false` where it says something else by now.
fn put<T>(
    path: &Path,
    before: Option<&str>,
    after: Option<&str>,
    made: &T,
    log: &mut impl ChangeLog<T>,
) -> Result<bool, FileProblem> {
    let target = target(path)?;
    // Of a link only the link is taken away; what it leads to may have other readers.
    let place = match (&target, after) {
        (Some(target), Some(_)) => target.clone(),
        (None, _) | (_, None) => path.to_owned(),
    };
    let (Some(folder), Some(name)) = (place.parent(), place.file_name()) else {
        return Err(FileProblem::NotOwned);
    };
    // Only one of our writers runs at a time, and the record is settled when it begins. One
    // that ended after that can have left these behind.
    let beside = |end: &str| folder.join(format!(".{}.switchboard-{end}", name.to_string_lossy()));
    let (next, old) = (beside("next"), beside("old"));
    clear(&next)?;
    clear(&old)?;
    let trace = match after {
        Some(after) => {
            fs::create_dir_all(folder)?;
            let mode = match &target {
                Some(target) => fs::metadata(target)?.permissions().mode() & 0o7777,
                None => 0o600,
            };
            if let Err(problem) = prepare(&next, after, mode) {
                clear(&next)?;
                return Err(problem);
            }
            Trace::UntilMade(next)
        }
        None => Trace::OnceMade(old),
    };
    if let Err(problem) = log.intend(made, &trace) {
        trace.clear()?;
        return Err(problem);
    }
    let moved = (|| {
        if read(path)?.as_deref() != before {
            return Ok(false);
        }
        step()?;
        match &trace {
            Trace::UntilMade(next) => fs::rename(next, &place)?,
            Trace::OnceMade(old) => fs::rename(&place, old)?,
        }
        Ok(true)
    })();
    // The trace stays until this is written down.
    log.settle(matches!(moved, Ok(true)).then_some(made))?;
    if let Err(problem) = trace.clear() {
        // The change is what it is. The next writer clears this.
        tracing::debug!(%problem, "a file of the setup was left beside the settings");
    }
    moved
}

fn prepare(next: &Path, text: &str, mode: u32) -> Result<(), FileProblem> {
    step()?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(next)?;
    step()?;
    file.write_all(text.as_bytes())?;
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
#[path = "owner_file_test.rs"]
mod tests;
