//! Strip inherited and explicit `REX_*` variables before spawning Router children.

use std::ffi::{OsStr, OsString};

/// Returns true when an environment variable name belongs to the `REX_*` family.
#[must_use]
pub fn is_rex_env_key(key: &OsStr) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        key.as_bytes().starts_with(b"REX_")
    }
    #[cfg(not(unix))]
    {
        key.to_string_lossy().starts_with("REX_")
    }
}

/// Removes every inherited and explicitly queued `REX_*` variable from a `std::process::Command`.
pub fn strip_rex_env_std(command: &mut std::process::Command) {
    let explicit: Vec<OsString> = command
        .get_envs()
        .filter(|&(key, value)| value.is_some() && is_rex_env_key(key))
        .map(|(key, _)| key.to_os_string())
        .collect();
    for key in explicit {
        command.env_remove(key);
    }
    for (key, _) in std::env::vars_os() {
        if is_rex_env_key(&key) {
            command.env_remove(key);
        }
    }
}

/// Removes every inherited and explicitly queued `REX_*` variable from a `tokio::process::Command`.
pub fn strip_rex_env_tokio(command: &mut tokio::process::Command) {
    strip_rex_env_std(command.as_std_mut());
}
