//! Descriptor-relative traversal. Never open a special file, even for cleanup.
use super::{
    SkillProjectionError as Error,
    directories::{child, verify_file},
    workspace_skill_bundle_digest,
};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use std::{
    fs::File,
    io::{Read, Write},
};
use switchboard_account_contracts::{
    MAX_SKILL_BUNDLE_BYTES, MAX_WORKSPACE_SKILL_FILES, MAX_WORKSPACE_SKILLS, WorkspaceSkillFile,
    WorkspaceSkillSpec,
};

pub(super) fn kind(parent: &File, name: &str) -> Result<Option<FileType>, Error> {
    match fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some(FileType::from_raw_mode(stat.st_mode))),
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(_) => Err(Error::UnsafeTree),
    }
}

fn entries(dir: &File) -> Result<Vec<String>, Error> {
    let mut names = Vec::new();
    for entry in fs::Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_str().map_err(|_| Error::UnsafeTree)?;
        if name != "." && name != ".." {
            if names.len() >= MAX_WORKSPACE_SKILL_FILES {
                return Err(Error::UnsafeTree);
            }
            names.push(name.to_owned());
        }
    }
    names.sort_unstable();
    Ok(names)
}

fn checked_file(parent: &File, name: &str) -> Result<File, Error> {
    let file = File::from(fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    verify_file(&file)?;
    Ok(file)
}

#[derive(Default)]
struct Readback {
    skills: Vec<WorkspaceSkillSpec>,
    bytes: usize,
    files: usize,
    invalid: bool,
}
impl Readback {
    fn read_file(&mut self, parent: &File, name: &str, path: String) -> Result<(), Error> {
        let file = checked_file(parent, name)?;
        self.files += 1;
        let remaining = MAX_SKILL_BUNDLE_BYTES.saturating_sub(self.bytes + path.len());
        if self.files > MAX_WORKSPACE_SKILL_FILES || file.metadata()?.len() > remaining as u64 {
            return Err(Error::UnsafeTree);
        }
        let mut bytes = Vec::new();
        file.take(remaining as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > remaining {
            return Err(Error::UnsafeTree);
        }
        self.bytes += bytes.len() + path.len();
        if let (Some(skill), Ok(content)) = (self.skills.last_mut(), String::from_utf8(bytes)) {
            skill
                .relative_files
                .push(WorkspaceSkillFile { path, content });
        } else {
            self.invalid = true;
        }
        Ok(())
    }

    fn read_directory(&mut self, dir: &File, prefix: &str) -> Result<(), Error> {
        let names = entries(dir)?;
        if names.is_empty() {
            self.invalid = true;
        }
        for name in names {
            let path = format!("{prefix}{name}");
            if path.len() > 512 {
                return Err(Error::UnsafeTree);
            }
            match kind(dir, &name)? {
                Some(FileType::Directory) => {
                    self.read_directory(&child(dir, &name)?, &format!("{path}/"))?
                }
                Some(FileType::RegularFile) => self.read_file(dir, &name, path)?,
                _ => return Err(Error::UnsafeTree),
            }
        }
        Ok(())
    }
}

pub(super) fn read_digest(dir: &File) -> Result<Option<String>, Error> {
    let mut tree = Readback::default();
    for name in entries(dir)? {
        match kind(dir, &name)? {
            Some(FileType::Directory) => {
                if tree.skills.len() >= MAX_WORKSPACE_SKILLS {
                    return Err(Error::UnsafeTree);
                }
                let skill = child(dir, &name)?;
                tree.skills.push(WorkspaceSkillSpec {
                    name,
                    relative_files: Vec::new(),
                });
                tree.read_directory(&skill, "")?;
            }
            Some(FileType::RegularFile) => {
                checked_file(dir, &name)?;
                tree.invalid = true;
            }
            _ => return Err(Error::UnsafeTree),
        }
    }
    if tree.invalid {
        return Ok(None);
    }
    match workspace_skill_bundle_digest(&tree.skills) {
        Ok(digest) => Ok(Some(digest)),
        Err(Error::InvalidBundle(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

pub(super) type Step<'a> = dyn FnMut() -> Result<(), Error> + 'a;

pub(super) fn create_dir(parent: &File, name: &str, step: &mut Step<'_>) -> Result<File, Error> {
    fs::mkdirat(parent, name, Mode::from_raw_mode(0o700))?;
    step()?;
    child(parent, name)
}

fn write_file(dir: &File, path: &str, bytes: &[u8], step: &mut Step<'_>) -> Result<(), Error> {
    if let Some((first, rest)) = path.split_once('/') {
        let next = if kind(dir, first)?.is_some() {
            child(dir, first)?
        } else {
            create_dir(dir, first, step)?
        };
        write_file(&next, rest, bytes, step)?;
        next.sync_all()?;
        return Ok(());
    }
    let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mut file = File::from(fs::openat(dir, path, flags, Mode::from_raw_mode(0o600))?);
    step()?;
    verify_file(&file)?;
    file.write_all(bytes)?;
    step()?;
    file.sync_all()?;
    verify_file(&file)
}

pub(super) fn stage(
    dir: &File,
    skills: &[WorkspaceSkillSpec],
    step: &mut Step<'_>,
) -> Result<(), Error> {
    for skill in skills {
        let folder = create_dir(dir, &skill.name, step)?;
        for file in &skill.relative_files {
            write_file(&folder, &file.path, file.content.as_bytes(), step)?;
        }
        folder.sync_all()?;
    }
    dir.sync_all()?;
    Ok(())
}

pub(super) fn remove_tree(
    parent: &File,
    name: &str,
    depth: usize,
    step: &mut Step<'_>,
) -> Result<(), Error> {
    if depth > 258 {
        return Err(Error::UnsafeTree);
    }
    let dir = child(parent, name)?;
    for entry in entries(&dir)? {
        match kind(&dir, &entry)? {
            Some(FileType::Directory) => remove_tree(&dir, &entry, depth + 1, step)?,
            Some(FileType::RegularFile) => {
                checked_file(&dir, &entry)?;
                fs::unlinkat(&dir, &entry, AtFlags::empty())?;
                step()?;
            }
            _ => return Err(Error::UnsafeTree),
        }
    }
    dir.sync_all()?;
    fs::unlinkat(parent, name, AtFlags::REMOVEDIR)?;
    step()
}
