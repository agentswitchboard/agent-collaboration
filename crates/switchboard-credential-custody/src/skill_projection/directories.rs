use super::SkillProjectionError as Error;
use rustix::{
    fs::{self, Mode, OFlags},
    io::Errno,
};
use std::{
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unsafe skill root")]
pub struct SkillRootError;

fn directory_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

fn owned_directory(directory: &File, private: bool) -> Result<(), SkillRootError> {
    let meta = directory.metadata().map_err(|_| SkillRootError)?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o022 != 0
        || (private && meta.mode() & 0o7777 != 0o700)
    {
        return Err(SkillRootError);
    }
    Ok(())
}

// Walk from /, never resolving a symlink even above the final component.
// Missing optional paths are distinct from inaccessible or redirected ones.
fn open_path(path: &Path) -> Result<Option<File>, SkillRootError> {
    if !path.is_absolute() || path.components().any(|p| p == Component::ParentDir) {
        return Err(SkillRootError);
    }
    let mut current =
        fs::open("/", directory_flags(), Mode::empty()).map_err(|_| SkillRootError)?;
    // macOS spells /private/var and /private/tmp as /var and /tmp. Start
    // those walks one level deeper without following even the system links.
    #[cfg(target_os = "macos")]
    if path.starts_with("/var") || path.starts_with("/tmp") {
        current = fs::openat(&current, "private", directory_flags(), Mode::empty())
            .map_err(|_| SkillRootError)?;
    }
    for component in path.components() {
        if let Component::Normal(name) = component {
            current = match fs::openat(&current, name, directory_flags(), Mode::empty()) {
                Ok(fd) => fd,
                Err(Errno::NOENT) => return Ok(None),
                Err(_) => return Err(SkillRootError),
            };
        }
    }
    Ok(Some(File::from(current)))
}

pub(super) fn private_root(path: &Path) -> Result<File, SkillRootError> {
    let dir = open_path(path)?.ok_or(SkillRootError)?;
    owned_directory(&dir, true)?;
    Ok(dir)
}

/// Check existing ancestors before a home manager provisions missing directories.
pub fn check_skill_root_location(path: &Path) -> Result<(), SkillRootError> {
    if let Some(dir) = open_path(path)? {
        owned_directory(&dir, true)?;
    }
    Ok(())
}

/// Launch path metadata only. Listing a root does not enforce read-only access
/// in the Router or grant any permission in a harness.
pub fn resolve_profile_skill_roots(
    profile_roots: &[PathBuf],
    ambient_home: Option<&Path>,
) -> Result<Vec<PathBuf>, SkillRootError> {
    let mut roots = Vec::new();
    for root in profile_roots {
        private_root(root)?;
        if !roots.contains(root) {
            roots.push(root.clone());
        }
    }
    if let Some(home) = ambient_home {
        let path = home.join(".agents/skills");
        if let Some(dir) = open_path(&path)? {
            owned_directory(&dir, false)?;
            if !roots.contains(&path) {
                roots.push(path);
            }
        }
    }
    Ok(roots)
}

pub(super) fn child(parent: &File, name: &str) -> Result<File, Error> {
    let dir = File::from(
        fs::openat(parent, name, directory_flags(), Mode::empty())
            .map_err(|_| Error::UnsafeTree)?,
    );
    owned_directory(&dir, true).map_err(|_| Error::UnsafeTree)?;
    Ok(dir)
}

pub(super) fn verify_file(file: &File) -> Result<(), Error> {
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o7777 != 0o600
    {
        return Err(Error::UnsafeTree);
    }
    Ok(())
}
