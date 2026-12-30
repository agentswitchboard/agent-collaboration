//! Per-user tool locations Router sessions may write, shared by the Host that creates
//! them and the session profile that grants them.
//!
//! Locations are relative to the host's home. A grant covers only its own subtree, so a
//! sandboxed first install cannot create a missing parent; the Host creates missing
//! locations at startup instead.
use std::{
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

/// Locations `workspace-write` sessions may write: caches, content stores and the
/// toolchain homes package managers and build systems install into. These are shared
/// tool state: a write here can affect later runs in other sessions and the owner's
/// own builds, which matches what `workspace-write` already allows through source.
pub const WORKSPACE_TOOL_LOCATIONS: [&str; 23] = [
    // Platform and XDG caches: SwiftPM, Xcode, clang modules, Go builds, Homebrew, pip, uv.
    "Library/Caches",
    ".cache",
    // JavaScript package managers, their stores and self-managed versions.
    "Library/pnpm",
    ".local/share/pnpm",
    ".local/state/pnpm",
    ".pnpm-store",
    ".pnpm-state",
    ".local/state/nextest",
    ".npm",
    ".yarn",
    ".bun/install/cache",
    // Rust toolchains and Cargo's registry, git checkouts and package-cache lock.
    ".cargo",
    ".rustup",
    // Go modules and JVM dependency caches.
    "go/pkg",
    ".gradle",
    ".m2",
    // Swift package state and Xcode derived data and simulators.
    "Library/org.swift.swiftpm",
    ".swiftpm",
    "Library/Developer",
    // Python and polyglot tool installs; uv keeps its macOS data here when it exists.
    ".local/share/uv",
    "Library/Application Support/uv",
    ".local/share/mise",
    ".local/state/mise",
];

/// Locations `write-restricted` sessions may write: caches and content stores only.
///
/// Toolchain homes stay read-only because the owner's unsandboxed commands execute
/// from them (`~/.cargo/bin/cargo` dispatches into `~/.rustup/toolchains`, pnpm's `npm`
/// into `~/Library/pnpm/global`), and these agents read untrusted content. Cached
/// sources and build products remain writable; poisoning them is a residual risk.
pub const RESTRICTED_TOOL_LOCATIONS: [&str; 24] = [
    "Library/Caches",
    ".cache/uv",
    ".cache/clang",
    ".cache/nodejs-compile-cache",
    "Library/pnpm/store",
    ".local/share/pnpm/store",
    ".pnpm-store",
    ".pnpm-state",
    ".local/state/nextest",
    ".npm/_cacache",
    ".npm/_logs",
    ".yarn/berry/cache",
    ".bun/install/cache",
    ".cargo/registry",
    ".cargo/git",
    ".cargo/.package-cache",
    ".cargo/.package-cache-mutate",
    ".cargo/.global-cache",
    ".cargo/.global-cache-journal",
    "go/pkg/mod",
    ".gradle/caches",
    ".m2/repository",
    "Library/org.swift.swiftpm/security",
    "Library/Developer/Xcode/DerivedData",
];

/// Granted entries that are files Cargo creates itself, never directories.
const TOOL_LOCATION_FILES: [&str; 4] = [
    ".cargo/.package-cache",
    ".cargo/.package-cache-mutate",
    ".cargo/.global-cache",
    ".cargo/.global-cache-journal",
];

/// Granted locations the Host must never create, because their existence changes
/// where a tool keeps its data: uv prefers its legacy macOS folder whenever it exists,
/// so creating it would move the owner's uv to an empty folder.
const GRANT_ONLY_TOOL_LOCATIONS: [&str; 1] = ["Library/Application Support/uv"];

/// Whether the Host creates `location` when missing.
fn host_creates(location: &str) -> bool {
    !TOOL_LOCATION_FILES.contains(&location) && !GRANT_ONLY_TOOL_LOCATIONS.contains(&location)
}

/// Paths inside the tool locations that stay read-only: executables on the owner's
/// `PATH`, caches whose contents the owner's commands execute, and files the owner's
/// shells source or tools load as configuration or credentials. A session writing
/// these could run code in the owner's next unsandboxed shell or build. pnpm 10 and
/// earlier link global bins into the `Library/pnpm` root itself, which stays writable
/// for `workspace-write`. Native does not report these exceptions back.
pub const READ_ONLY_INSIDE_TOOL_LOCATIONS: [&str; 27] = [
    "Library/pnpm/bin",
    ".local/share/mise/shims",
    ".yarn/bin",
    // Caches whose contents unsandboxed commands execute: `pnpm dlx` installs,
    // Playwright browsers, bazelisk downloads and uv tool environments.
    "Library/Caches/pnpm/dlx",
    "Library/Caches/ms-playwright",
    "Library/Caches/bazelisk",
    ".cache/uv/environments-v2",
    "Library/Caches/uv/environments-v2",
    "Library/Caches/mbx/shims",
    "Library/Caches/mbx/cargo-install",
    ".cargo/bin",
    ".cargo/env",
    ".cargo/env.fish",
    ".cargo/env.nu",
    ".cargo/env.ps1",
    ".cargo/env.tcsh",
    ".cargo/config",
    ".cargo/config.toml",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".gradle/init.d",
    ".gradle/init.gradle",
    ".gradle/init.gradle.kts",
    ".gradle/gradle.properties",
    ".m2/settings.xml",
    ".m2/settings-security.xml",
    "Library/Application Support/uv/credentials",
];

/// Creates missing tool-location directories under `home`, best effort.
///
/// Runs in the unsandboxed Host so a session's first install can populate a location
/// whose parent did not exist. A location that cannot be created is logged and left
/// to its tool; it must not stop the Host.
pub async fn prepare_router_tool_locations(home: &Path) {
    prepare_router_tool_locations_with_tmp(
        home,
        Path::new(SYSTEM_TMP_ROOT),
        current_effective_uid(),
    )
    .await;
}

pub async fn prepare_router_tool_locations_with_tmp(home: &Path, tmp_root: &Path, uid: u32) {
    let restricted = restricted_uid_tool_locations(uid);
    let directories = WORKSPACE_TOOL_LOCATIONS
        .iter()
        .chain(RESTRICTED_TOOL_LOCATIONS.iter())
        .filter(|location| host_creates(location))
        .copied()
        .chain(restricted.iter().map(String::as_str));
    for location in directories {
        let path = home.join(location);
        if let Err(error) = tokio::fs::create_dir_all(&path).await {
            tracing::warn!(
                location = %path.display(),
                error = %error,
                "could not create Router tool location"
            );
        }
    }
    verified_pnpm_lock_directories(tmp_root, uid).await;
}

#[cfg(target_os = "macos")]
pub const SYSTEM_TMP_ROOT: &str = "/private/tmp";
#[cfg(not(target_os = "macos"))]
pub const SYSTEM_TMP_ROOT: &str = "/tmp";

pub fn current_effective_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

pub fn restricted_uid_tool_locations(uid: u32) -> [String; 1] {
    [format!(".cache/tsx-{uid}")]
}

pub const PNPM_LOCK_DIRECTORY_PREFIXES: [&str; 4] = [
    "pnpm-store-operation-locks",
    "pnpm-dir-locks",
    "pnpm-verify-deps-install-locks",
    "pnpm-modules-swaps",
];

pub fn pnpm_lock_directories(tmp_root: &Path, uid: u32) -> Vec<PathBuf> {
    PNPM_LOCK_DIRECTORY_PREFIXES
        .iter()
        .map(|prefix| tmp_root.join(format!("{prefix}-{uid}")))
        .collect()
}

// Open without following links so permission repairs apply to the inspected directory.
fn prepare_lock_directory(path: &Path, uid: u32) -> io::Result<()> {
    use rustix::fs::{Mode, OFlags, open};
    if let Err(error) = std::fs::DirBuilder::new().mode(0o700).create(path)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    let folder = std::fs::File::from(open(
        path,
        OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let metadata = folder.metadata()?;
    if metadata.uid() != uid {
        return Err(io::Error::other("foreign pnpm lock directory"));
    }
    if metadata.mode() & 0o7777 != 0o700 {
        folder.set_permissions(std::fs::Permissions::from_mode(0o700))?;
    }
    let current = std::fs::symlink_metadata(path)?;
    if !current.is_dir()
        || current.dev() != metadata.dev()
        || current.ino() != metadata.ino()
        || current.uid() != uid
        || current.mode() & 0o7777 != 0o700
    {
        return Err(io::Error::other("unsafe pnpm lock directory"));
    }
    Ok(())
}

pub async fn verified_pnpm_lock_directories(tmp_root: &Path, uid: u32) -> Vec<PathBuf> {
    let paths = pnpm_lock_directories(tmp_root, uid);
    tokio::task::spawn_blocking(move || {
        paths
            .into_iter()
            .filter(|path| {
                if let Err(error) = prepare_lock_directory(path, uid) {
                    tracing::warn!(location=%path.display(),%error,"pnpm lock directory withheld");
                    return false;
                }
                true
            })
            .collect()
    })
    .await
    .unwrap_or_else(|error| {
        tracing::warn!(%error,"pnpm lock verification unavailable");
        Vec::new()
    })
}

#[cfg(test)]
#[path = "router_tool_locations_test.rs"]
mod tests;
