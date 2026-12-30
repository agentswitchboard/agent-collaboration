//! Remove stale files left by earlier Router versions at startup.
use interactive_session_token_file::{ManagedSessionTokenFiles, TOKEN_DIRECTORY_NAME};
use std::{fs, io, path::Path};

fn ensure_private_directory(dir: &Path) -> io::Result<()> {
    create_private_directory(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // Never set a mode through a symlink: the directory itself must be real.
        if !fs::symlink_metadata(dir)?.file_type().is_dir() {
            return Err(io::Error::other(
                "the token directory must be a real directory, not a symlink",
            ));
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn create_private_directory(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)
    }
}

fn is_stdio_token_file_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix("mcp-"))
        .and_then(|rest| rest.strip_suffix(".token"))
        .is_some_and(|hex| {
            hex.len() == 32
                && hex
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

pub(super) fn sweep_stdio_token_dir(dir: &Path) -> io::Result<()> {
    if let Some(service_directory) = managed_service_directory(dir) {
        create_private_directory(service_directory)?;
        return ManagedSessionTokenFiles::new(service_directory)
            .sweep_stale_token_files()
            .map_err(io::Error::other);
    }
    ensure_private_directory(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && is_stdio_token_file_name(&entry.file_name()) {
            let _removed = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn managed_files_for_stdio_dir(dir: &Path) -> Option<ManagedSessionTokenFiles> {
    managed_service_directory(dir).map(ManagedSessionTokenFiles::new)
}

fn managed_service_directory(dir: &Path) -> Option<&Path> {
    if dir.file_name()? == TOKEN_DIRECTORY_NAME {
        let service = dir.parent()?;
        return Some(if service.as_os_str().is_empty() {
            Path::new(".")
        } else {
            service
        });
    }
    None
}

pub(super) fn remove_empty_directory(dir: &Path) {
    if let Some(files) = managed_files_for_stdio_dir(dir) {
        let _removed = files.remove_empty_directory();
    } else {
        let _removed = fs::remove_dir(dir);
    }
}
