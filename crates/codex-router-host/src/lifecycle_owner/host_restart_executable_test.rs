use super::{select_verified_router_executable_sync, verify_router_executable_sync};
#[cfg(target_os = "macos")]
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;
#[cfg(target_os = "macos")]
use switchboard_local_peer_auth::OwnProgram;
use switchboard_local_peer_auth::OwnProgramPolicy;

#[cfg(target_os = "macos")]
fn current_router_policy() -> OwnProgramPolicy {
    let pin = switchboard_local_peer_auth::PinnedTestProgram::current_process(OwnProgram::Router)
        .expect("signed test binary");
    OwnProgramPolicy::pinned_test(vec![pin])
}

#[cfg(not(target_os = "macos"))]
fn current_router_policy() -> OwnProgramPolicy {
    OwnProgramPolicy::for_current_build()
}

#[test]
fn rejects_relative_path_and_missing_target() {
    let policy = current_router_policy();
    assert!(verify_router_executable_sync(std::path::Path::new("relative/bin"), &policy).is_err());
    let dir = tempfile::tempdir().expect("dir");
    assert!(verify_router_executable_sync(&dir.path().join("missing"), &policy).is_err());
}

#[test]
fn resolves_symlink_to_signed_router_and_verifies_target() {
    let dir = tempfile::tempdir().expect("dir");
    let current = std::env::current_exe().expect("current exe");
    let link = dir.path().join("codex-router");
    symlink(&current, &link).expect("symlink");
    let policy = current_router_policy();
    let resolved =
        verify_router_executable_sync(&link, &policy).expect("symlink to signed binary must pass");
    assert_eq!(
        resolved,
        std::fs::canonicalize(&current).expect("canonical")
    );
}

#[test]
fn selector_prefers_wished_path_falls_back_to_last_good_and_refuses_when_both_fail() {
    let dir = tempfile::tempdir().expect("dir");
    let current = std::env::current_exe().expect("current exe");
    let canonical = std::fs::canonicalize(&current).expect("canonical");
    let link = dir.path().join("codex-router");
    symlink(&current, &link).expect("symlink");
    let policy = current_router_policy();

    // 1. Wished symlink valid -> launches by the wished symlink path.
    let selected = select_verified_router_executable_sync(&link, Some(&canonical), &policy)
        .expect("valid symlink");
    assert_eq!(selected.launch_path(), link.as_path());
    assert_eq!(selected.resolved_path(), canonical.as_path());

    // 2. Wished symlink missing -> falls back to verified last good file.
    std::fs::remove_file(&link).expect("remove symlink");
    let fallback = select_verified_router_executable_sync(&link, Some(&canonical), &policy)
        .expect("fallback to last good file");
    assert_eq!(fallback.launch_path(), canonical.as_path());
    assert_eq!(fallback.resolved_path(), canonical.as_path());

    // 3. Both missing -> refuses.
    let missing = dir.path().join("also-missing");
    assert!(select_verified_router_executable_sync(&link, Some(&missing), &policy).is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn rejects_script_unsigned_copy_and_copy_with_changed_byte() {
    let dir = tempfile::tempdir().expect("dir");
    let policy = current_router_policy();

    // 1. Executable shell script.
    let script = dir.path().join("script-router");
    std::fs::write(&script, b"#!/bin/sh\nexit 0\n").expect("write script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    assert!(
        verify_router_executable_sync(&script, &policy).is_err(),
        "script must be rejected"
    );

    // 2. Copy of signed binary with one flipped byte (invalidates signature).
    let current = std::env::current_exe().expect("current exe");
    let tampered = dir.path().join("tampered-router");
    let mut bytes = std::fs::read(&current).expect("read current exe");
    let idx = bytes.len() / 2;
    bytes[idx] ^= 0xff;
    std::fs::write(&tampered, &bytes).expect("write tampered");
    std::fs::set_permissions(&tampered, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    assert!(
        verify_router_executable_sync(&tampered, &policy).is_err(),
        "copy with a changed byte must be rejected"
    );

    // 3. Unsigned compiled binary (codesign --remove-signature).
    let unsigned = dir.path().join("unsigned-router");
    std::fs::copy(&current, &unsigned).expect("copy current exe");
    std::fs::set_permissions(&unsigned, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let stripped = std::process::Command::new("codesign")
        .args(["--remove-signature"])
        .arg(&unsigned)
        .status()
        .expect("codesign remove-signature");
    assert!(stripped.success());
    assert!(
        verify_router_executable_sync(&unsigned, &policy).is_err(),
        "unsigned copy must be rejected"
    );

    // 4. Symlink to tampered binary is also rejected.
    let link = dir.path().join("link-to-tampered");
    symlink(&tampered, &link).expect("symlink");
    assert!(
        verify_router_executable_sync(&link, &policy).is_err(),
        "symlink to tampered binary must be rejected"
    );

    // 5. Release policy rejects the signed test binary.
    assert!(
        verify_router_executable_sync(&current, &OwnProgramPolicy::release()).is_err(),
        "release policy must reject test binary"
    );
}
