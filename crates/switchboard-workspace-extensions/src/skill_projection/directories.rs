use std::{
    fs,
    io::{self, Write},
    os::unix::fs::{PermissionsExt, symlink},
    path::{Component, Path},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid skill root")]
pub struct SkillRootError;

pub fn check_skill_root_location(path: &Path) -> Result<(), SkillRootError> {
    if !path.is_absolute() || path.components().any(|p| p == Component::ParentDir) {
        return Err(SkillRootError);
    }
    Ok(())
}

fn parent_of(path: &Path) -> io::Result<&Path> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    Ok(parent)
}

/// Replace a profile file at its own directory entry, without writing through
/// a pre-existing link. Identical files keep their inode and modification time.
pub fn write_if_changed(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.is_file()
        && meta.permissions().mode() & 0o7777 == mode
        && meta.len() == bytes.len() as u64
        && fs::read(path)? == bytes
    {
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(parent_of(path)?)?;
    file.write_all(bytes)?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|err| err.error)?;
    Ok(())
}

/// Keep user-created files and populated directories. Only an empty placeholder
/// or a link at a compiler-owned destination can be replaced.
pub fn link_if_present(source: &Path, destination: &Path) -> io::Result<()> {
    let present = source.try_exists()?;
    match fs::symlink_metadata(destination) {
        Ok(meta) if meta.is_symlink() => {
            if !present {
                if !destination.try_exists()? {
                    fs::remove_file(destination)?;
                }
                return Ok(());
            }
            if fs::read_link(destination)? == source {
                return Ok(());
            }
        }
        Ok(meta) if meta.is_dir() && present => {
            if fs::read_dir(destination)?.next().transpose()?.is_some() {
                return Ok(());
            }
            fs::remove_dir(destination)?;
        }
        Ok(_) => return Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    if present {
        let stage = tempfile::tempdir_in(parent_of(destination)?)?;
        let link = stage.path().join("link");
        symlink(std::path::absolute(source)?, &link)?;
        fs::rename(link, destination)?;
    }
    Ok(())
}
