//! The file description, including a login child's inherited copy, owns the lock.
use fs2::FileExt;
use std::{
    fs::{DirBuilder, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};
use uuid::Uuid;

pub fn private_directory(dir: &Path) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}
pub fn lock_file(root: &Path, id: Uuid) -> std::io::Result<File> {
    let dir = root.join("antigravity-accounts").join(id.to_string());
    private_directory(&dir)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed())
        .open(dir.join("auth.lock"))?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}
pub fn lock_shared(root: &Path, id: Uuid) -> std::io::Result<File> {
    let file = lock_file(root, id)?;
    FileExt::try_lock_shared(&file)?;
    Ok(file)
}
