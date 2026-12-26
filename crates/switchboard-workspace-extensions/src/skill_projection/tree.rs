//! A complete directory is prepared beside its destination. Atomic exchange
//! leaves existing readers on the old tree until they reopen the path.
use super::SkillProjectionError as Error;
use std::{
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
};
use switchboard_account_contracts::{
    MAX_SKILL_BUNDLE_BYTES, MAX_WORKSPACE_SKILL_FILES, MAX_WORKSPACE_SKILLS, WorkspaceSkillFile,
    WorkspaceSkillSpec,
};

pub(super) fn replace_directory(
    destination: &Path,
    build: impl FnOnce(&Path) -> Result<(), Error>,
) -> Result<(), Error> {
    let parent = destination.parent().ok_or(Error::UnsafeTree)?;
    fs::create_dir_all(parent)?;
    let staging = tempfile::Builder::new()
        .prefix(".workspace-stage-")
        .tempdir_in(parent)?;
    let next = staging.path().join("ready");
    fs::create_dir(&next)?;
    build(&next)?;
    File::open(&next)?.sync_all()?;
    move_directory_into_place(&next, destination)?;
    Ok(())
}

/// A directory that was there takes the place of `next`, for the caller to remove.
pub(crate) fn move_directory_into_place(next: &Path, destination: &Path) -> io::Result<()> {
    let parent = destination.parent().ok_or(io::ErrorKind::InvalidInput)?;
    match fs::symlink_metadata(destination) {
        Ok(_) => {
            #[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
            rustix::fs::renameat_with(
                rustix::fs::CWD,
                next,
                rustix::fs::CWD,
                destination,
                rustix::fs::RenameFlags::EXCHANGE,
            )?;
            #[cfg(not(any(
                target_vendor = "apple",
                target_os = "linux",
                target_os = "android"
            )))]
            return Err(io::ErrorKind::Unsupported.into());
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => fs::rename(next, destination)?,
        Err(err) => return Err(err),
    }
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn mode(content: &str) -> u32 {
    if content.starts_with("#!") {
        0o755
    } else {
        0o644
    }
}

pub(super) fn write_skill(dir: &Path, skill: &WorkspaceSkillSpec) -> Result<(), Error> {
    for file in &skill.relative_files {
        let path = dir.join(&file.path);
        fs::create_dir_all(path.parent().ok_or(Error::UnsafeTree)?)?;
        let mut output = File::create_new(path)?;
        output.write_all(file.content.as_bytes())?;
        output.set_permissions(fs::Permissions::from_mode(mode(&file.content)))?;
        output.sync_all()?;
    }
    Ok(())
}

pub(super) fn write_skills(dir: &Path, skills: &[WorkspaceSkillSpec]) -> Result<(), Error> {
    fs::create_dir_all(dir)?;
    for skill in skills {
        write_skill(&dir.join(&skill.name), skill)?;
    }
    Ok(())
}

#[derive(Default)]
struct Budget {
    remaining: usize,
    files: usize,
}

fn entries(dir: &Path) -> Result<Vec<String>, Error> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        names.push(
            entry?
                .file_name()
                .into_string()
                .map_err(|_| Error::UnsafeTree)?,
        );
        if names.len() > MAX_WORKSPACE_SKILL_FILES {
            return Err(Error::UnsafeTree);
        }
    }
    names.sort_unstable();
    Ok(names)
}

fn read_files(
    root: &Path,
    relative: &Path,
    budget: &mut Budget,
    files: &mut Vec<WorkspaceSkillFile>,
) -> Result<(), Error> {
    let names = entries(&root.join(relative))?;
    if names.is_empty() {
        return Err(Error::UnsafeTree);
    }
    for name in names {
        let path = relative.join(name);
        let text = path.to_str().ok_or(Error::UnsafeTree)?;
        if text.len() > 512 {
            return Err(Error::UnsafeTree);
        }
        let full = root.join(&path);
        let meta = fs::symlink_metadata(&full)?;
        if meta.is_dir() {
            read_files(root, &path, budget, files)?;
        } else {
            budget.files += 1;
            if !meta.is_file()
                || budget.files > MAX_WORKSPACE_SKILL_FILES
                || meta.len() > budget.remaining as u64
            {
                return Err(Error::UnsafeTree);
            }
            let content = fs::read_to_string(full)?;
            budget.remaining = budget
                .remaining
                .checked_sub(text.len() + content.len())
                .ok_or(Error::UnsafeTree)?;
            files.push(WorkspaceSkillFile {
                path: text.to_owned(),
                content,
            });
        }
    }
    Ok(())
}

pub(super) fn read_skills(root: &Path) -> Result<Vec<WorkspaceSkillSpec>, Error> {
    let mut budget = Budget {
        remaining: MAX_SKILL_BUNDLE_BYTES,
        files: 0,
    };
    let mut skills = Vec::new();
    for name in entries(root)? {
        let path = root.join(&name);
        if !fs::symlink_metadata(&path)?.is_dir() || skills.len() >= MAX_WORKSPACE_SKILLS {
            return Err(Error::UnsafeTree);
        }
        let mut relative_files = Vec::new();
        read_files(&path, Path::new(""), &mut budget, &mut relative_files)?;
        skills.push(WorkspaceSkillSpec {
            name,
            relative_files,
        });
    }
    Ok(skills)
}

/// Check the desired executable bits independently from the canonical digest.
pub(super) fn matches_skill(dir: &Path, skill: &WorkspaceSkillSpec) -> bool {
    let mut files = Vec::new();
    let mut budget = Budget {
        remaining: skill
            .relative_files
            .iter()
            .map(|file| file.path.len() + file.content.len())
            .sum(),
        files: 0,
    };
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
        || read_files(dir, Path::new(""), &mut budget, &mut files).is_err()
    {
        return false;
    }
    let mut wanted = skill.relative_files.iter().collect::<Vec<_>>();
    wanted.sort_unstable_by_key(|file| &file.path);
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    files.iter().eq(wanted)
        && files.iter().all(|file| {
            fs::metadata(dir.join(&file.path))
                .is_ok_and(|m| m.permissions().mode() & 0o777 == mode(&file.content))
        })
}

pub(super) fn matches_tree(dir: &Path, skills: &[WorkspaceSkillSpec]) -> bool {
    fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir())
        && entries(dir).is_ok_and(|items| items.len() == skills.len())
        && skills
            .iter()
            .all(|skill| matches_skill(&dir.join(&skill.name), skill))
}
