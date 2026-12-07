//! Private `0600` stdio token files the registry writes for ACP agents, in a `0700`
//! directory, and their removal.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use super::{encode_lowercase_hex, random_bytes};

pub(super) fn ensure_private_directory(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        // Never set a mode through a symlink: the directory itself must be real.
        if !fs::symlink_metadata(dir)?.file_type().is_dir() {
            return Err(io::Error::other(
                "the token directory must be a real directory, not a symlink",
            ));
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)?;
    }
    Ok(())
}

pub(super) fn write_private_token_file(dir: &Path, bearer_token: &str) -> io::Result<PathBuf> {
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
pub(super) fn is_stdio_token_file_name(name: &std::ffi::OsStr) -> bool {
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

pub(super) fn unlink_if_present(path: Option<PathBuf>) {
    if let Some(path) = path {
        let _removed = fs::remove_file(path);
    }
}
