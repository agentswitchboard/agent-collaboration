//! Single selector for verified `codex-router` executables across Host replacement,
//! Router child recovery, and explicit `host router restart`.
//!
//! Only [`select_verified_router_executable`] (and its sync sibling) can construct a
//! [`VerifiedRouterExecutable`], so no unchecked path can reach the Host replacement
//! `exec` or Router child starters.

use std::path::{Path, PathBuf};
use switchboard_local_peer_auth::{OwnProgram, OwnProgramPolicy};

/// A `codex-router` executable path verified against `OwnProgramPolicy` right before launch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct VerifiedRouterExecutable {
    launch_path: PathBuf,
    resolved_path: PathBuf,
}

impl VerifiedRouterExecutable {
    /// Path to pass to `Command::new` / `exec`: the wished path (preserving stable
    /// symlinks such as Homebrew's) when it verified, or the verified last-good path.
    pub(crate) fn launch_path(&self) -> &Path {
        &self.launch_path
    }

    /// Canonicalized target path that passed signature verification.
    pub(crate) fn resolved_path(&self) -> &Path {
        &self.resolved_path
    }
}

/// Answers "which `codex-router` file do I start now?":
/// 1. `wished_path`, resolved and verified now -> launch by `wished_path`;
/// 2. else `last_good_file`, verified again now -> launch by its resolved path;
/// 3. else `Err(reason)` -> nothing is started.
pub(crate) async fn select_verified_router_executable(
    wished_path: PathBuf,
    last_good_file: Option<PathBuf>,
    policy: OwnProgramPolicy,
) -> Result<VerifiedRouterExecutable, &'static str> {
    tokio::task::spawn_blocking(move || {
        select_verified_router_executable_sync(&wished_path, last_good_file.as_deref(), &policy)
    })
    .await
    .map_err(|_| "host replacement executable verification task failed")?
}

pub(crate) fn select_verified_router_executable_sync(
    wished_path: &Path,
    last_good_file: Option<&Path>,
    policy: &OwnProgramPolicy,
) -> Result<VerifiedRouterExecutable, &'static str> {
    match verify_router_executable_sync(wished_path, policy) {
        Ok(resolved_path) => Ok(VerifiedRouterExecutable {
            launch_path: wished_path.to_path_buf(),
            resolved_path,
        }),
        Err(first_error) => {
            let Some(fallback) = last_good_file else {
                return Err(first_error);
            };
            let resolved_path =
                verify_router_executable_sync(fallback, policy).map_err(|_| first_error)?;
            Ok(VerifiedRouterExecutable {
                launch_path: resolved_path.clone(),
                resolved_path,
            })
        }
    }
}

fn verify_router_executable_sync(
    executable: &Path,
    policy: &OwnProgramPolicy,
) -> Result<PathBuf, &'static str> {
    use std::os::unix::fs::PermissionsExt;

    if !executable.is_absolute() {
        return Err("host replacement executable must be an absolute path");
    }
    let resolved = std::fs::canonicalize(executable)
        .map_err(|_| "host replacement executable is unavailable")?;
    let metadata = std::fs::symlink_metadata(&resolved)
        .map_err(|_| "host replacement executable is unavailable")?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err("host replacement executable must be an executable regular file");
    }
    policy
        .verify_executable_file(&resolved, &[OwnProgram::Router])
        .map_err(|_| "host replacement executable is not a signed codex-router binary")?;
    Ok(resolved)
}

#[cfg(test)]
#[path = "host_restart_executable_test.rs"]
mod tests;
