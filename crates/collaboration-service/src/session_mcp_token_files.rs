//! Private `0600` stdio token files the registry writes for ACP agents, in a `0700`
//! directory, and their removal.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use collaboration_protocol::SessionId;
use interactive_session_token_file::{ManagedSessionTokenFiles, TOKEN_DIRECTORY_NAME};

use super::{encode_lowercase_hex, random_bytes};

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

pub(super) fn write_private_token_file(dir: &Path, bearer_token: &str) -> io::Result<PathBuf> {
    if let Some(service_directory) = managed_service_directory(dir) {
        create_private_directory(service_directory)?;
        return ManagedSessionTokenFiles::new(service_directory)
            .write_stdio_token(bearer_token)
            .map_err(io::Error::other);
    }
    ensure_private_directory(dir)?;
    let name_bytes = random_bytes::<16>()?;
    let mut file_name = String::with_capacity("mcp-".len() + 32 + ".token".len());
    file_name.push_str("mcp-");
    encode_lowercase_hex(&name_bytes, &mut file_name);
    file_name.push_str(".token");
    let path = dir.join(file_name);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    if let Err(error) = file
        .write_all(bearer_token.as_bytes())
        .and_then(|()| file.flush())
    {
        drop(file);
        let _removed = fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

/// `mcp-<32 lowercase hex>.token`, the only name [`write_private_token_file`] writes.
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

pub(super) fn write_managed_token_file(
    dir: Option<&Path>,
    session_id: &SessionId,
    bearer_token: &str,
) -> Option<PathBuf> {
    let files = managed_files_for_stdio_dir(dir?)?;
    match files.write_atomic_replace(&String::from(session_id.clone()), bearer_token) {
        Ok(path) => Some(path),
        Err(_) => {
            tracing::warn!("managed session bearer file unavailable; HTTP and stdio remain active");
            None
        }
    }
}

pub(super) fn remove_managed_token_file(path: &Path, session_id: &SessionId) {
    if let Some(files) = path.parent().and_then(managed_files_for_stdio_dir)
        && files.remove(&String::from(session_id.clone())).is_err()
    {
        tracing::warn!("could not remove revoked managed session bearer file");
    }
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

pub(super) fn unlink_if_present(path: Option<PathBuf>) {
    if let Some(path) = path {
        if let Some(files) = path.parent().and_then(managed_files_for_stdio_dir)
            && let Some(name) = path.file_name()
        {
            let _removed = files.remove_stdio_token(name);
        } else {
            let _removed = fs::remove_file(path);
        }
    }
}

pub(super) fn remove_empty_directory(dir: &Path) {
    if let Some(files) = managed_files_for_stdio_dir(dir) {
        let _removed = files.remove_empty_directory();
    } else {
        let _removed = fs::remove_dir(dir);
    }
}
