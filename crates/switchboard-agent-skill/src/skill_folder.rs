//! One skill in one program: what stands in its folder, and our files going in and out.
use crate::{
    installed_text::{installed, is_ours},
    skill_texts::Skill,
};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, ErrorKind, Write as _},
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
};

/// What stands in the skill's folder.
#[derive(Debug, Eq, PartialEq)]
pub enum Found {
    Nothing,
    /// Only files that one of our versions wrote, by their path below the folder.
    Ours(BTreeMap<String, String>),
    /// At least one thing in it is not ours.
    Persons,
}

/// Our own file on its way. A setup that was ended left it.
fn is_leftover(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(".switchboard-next")
}

/// Finder writes it into every folder that somebody has looked at.
const FINDER: &str = ".DS_Store";

/// Reads the folder. Nothing in it is followed.
pub fn look(folder: &Path) -> io::Result<Found> {
    match fs::symlink_metadata(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Found::Nothing),
        Err(error) => return Err(error),
        Ok(metadata) if !metadata.is_dir() => return Ok(Found::Persons),
        Ok(_) => {}
    }
    let mut files = BTreeMap::new();
    let mut folders = vec![(folder.to_owned(), String::new())];
    while let Some((folder, below)) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                return Ok(Found::Persons);
            };
            let kind = entry.file_type()?;
            let path = format!("{below}{name}");
            if kind.is_dir() {
                folders.push((entry.path(), format!("{path}/")));
            } else if !kind.is_file() {
                return Ok(Found::Persons);
            } else if name != FINDER && !is_leftover(&name) {
                match fs::read_to_string(entry.path()) {
                    Ok(text) if is_ours(&text) => {
                        files.insert(path, text);
                    }
                    Ok(_) => return Ok(Found::Persons),
                    Err(error) if error.kind() == ErrorKind::InvalidData => {
                        return Ok(Found::Persons);
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    if files.is_empty() {
        return Ok(Found::Nothing);
    }
    Ok(Found::Ours(files))
}

/// The files of this version, by their path below the folder.
pub fn wanted(skill: &Skill) -> BTreeMap<String, String> {
    skill
        .files
        .iter()
        .map(|file| (file.path.to_owned(), installed(file.text)))
        .collect()
}

/// Whether a link above leads out of what this user owns.
pub fn is_anothers(skills: &Path) -> bool {
    let there = skills.ancestors().find_map(|path| fs::metadata(path).ok());
    there.is_none_or(|there| !there.is_dir() || there.uid() != rustix::process::geteuid().as_raw())
}

/// Makes `had`, which stands there, into `wanted`. `SKILL.md` names the other files, so it is
/// the last one that goes in and the first one that goes out.
///
/// Every state between two steps has only files of ours, so the next setup finishes it.
pub fn replace(
    folder: &Path,
    had: &BTreeMap<String, String>,
    wanted: &BTreeMap<String, String>,
) -> io::Result<()> {
    let is_main = |path: &&String| path.as_str() == "SKILL.md";
    let gone = |path: &&String| !wanted.contains_key(*path);
    for path in had.keys().filter(is_main).filter(gone) {
        remove(folder, path, had)?;
    }
    let (main, others): (Vec<_>, Vec<_>) = wanted
        .iter()
        .filter(|(path, text)| had.get(*path) != Some(*text))
        .partition(|(path, _)| is_main(path));
    for (path, text) in others.into_iter().chain(main) {
        write(folder, path, had.get(path), text)?;
    }
    for path in had.keys().filter(|path| !is_main(path)).filter(gone) {
        remove(folder, path, had)?;
    }
    if wanted.is_empty() {
        remove_empty(folder)?;
    }
    Ok(())
}

/// The file still says what was judged.
fn unchanged(path: &Path, had: Option<&String>) -> io::Result<()> {
    let now = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error),
        Ok(metadata) if !metadata.is_file() => {
            return Err(io::Error::other("somebody has changed it meanwhile"));
        }
        Ok(_) => Some(fs::read_to_string(path)?),
    };
    if now.as_ref() == had {
        Ok(())
    } else {
        Err(io::Error::other("somebody has changed it meanwhile"))
    }
}

fn write(folder: &Path, path: &str, had: Option<&String>, text: &str) -> io::Result<()> {
    let place = folder.join(path);
    let (Some(parent), Some(name)) = (place.parent(), place.file_name()) else {
        return Err(ErrorKind::InvalidInput.into());
    };
    step()?;
    fs::create_dir_all(parent)?;
    let next = parent.join(format!(".{}.switchboard-next", name.to_string_lossy()));
    remove_file(&next)?;
    step()?;
    let done = write_beside(&next, &place, had, text);
    if done.is_err() {
        // Should this fail too, the next setup takes it away.
        let _is_left_over = remove_file(&next);
    }
    done
}

fn write_beside(next: &Path, place: &Path, had: Option<&String>, text: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(next)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    unchanged(place, had)?;
    step()?;
    fs::rename(next, place)
}

fn remove(folder: &Path, path: &str, had: &BTreeMap<String, String>) -> io::Result<()> {
    let place = folder.join(path);
    unchanged(&place, had.get(path))?;
    step()?;
    fs::remove_file(place)
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        Ok(()) | Err(_) => Ok(()),
    }
}

/// Takes out our folder and those in it, deepest first. One with something in it stays.
fn remove_empty(folder: &Path) -> io::Result<()> {
    let mut folders: Vec<PathBuf> = vec![folder.to_owned()];
    let mut at = 0;
    while let Some(next) = folders.get(at).cloned() {
        at += 1;
        for entry in fs::read_dir(next)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            } else if entry.file_name().to_str().is_some_and(is_leftover) {
                remove_file(&entry.path())?;
            }
        }
    }
    for folder in folders.iter().rev() {
        step()?;
        match fs::remove_dir(folder) {
            Err(error) if error.kind() != ErrorKind::DirectoryNotEmpty => return Err(error),
            Ok(()) | Err(_) => {}
        }
    }
    Ok(())
}

/// Where a test can end the setup between any two steps.
#[cfg(not(test))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "a test refuses the step here, as a full disk would"
)]
const fn step() -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
use tests::step;

#[cfg(test)]
#[path = "skill_folder_test.rs"]
pub mod tests;
