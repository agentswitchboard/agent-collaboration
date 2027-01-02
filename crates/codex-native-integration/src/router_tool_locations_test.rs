use super::*;

#[tokio::test]
async fn missing_directories_and_parents_are_created_but_cargo_files_are_not() {
    // Arrange: an empty home, so every location and parent (`.bun`, `go`, `.local`) is absent.
    let temp_root = tempfile::tempdir().unwrap();
    let home = temp_root.path().to_owned();
    std::fs::create_dir_all(&home).unwrap();

    // Act
    let system = tempfile::tempdir().unwrap();
    prepare_router_tool_locations_with_tmp(&home, system.path(), current_effective_uid()).await;
    assert!(
        home.join(format!(".cache/tsx-{}", current_effective_uid()))
            .is_dir()
    );

    // Assert
    for location in WORKSPACE_TOOL_LOCATIONS
        .iter()
        .chain(RESTRICTED_TOOL_LOCATIONS.iter())
        .filter(|location| host_creates(location))
    {
        assert!(home.join(location).is_dir(), "{location} was not created");
    }
    // Assert: creating uv's legacy folder would redirect the owner's uv.
    for location in GRANT_ONLY_TOOL_LOCATIONS {
        assert!(
            !home.join(location).exists(),
            "{location} must never be created"
        );
    }
    for file in TOOL_LOCATION_FILES {
        assert!(
            !home.join(file).exists(),
            "{file} must stay for Cargo to create"
        );
    }
}

#[test]
fn restricted_locations_exclude_toolchain_homes_and_executable_caches() {
    // Assert: executed caches inside granted caches are carved out read-only.
    for executed in [
        "Library/Caches/pnpm/dlx",
        "Library/Caches/ms-playwright",
        "Library/Caches/bazelisk",
        ".cache/uv/environments-v2",
        "Library/Caches/uv/environments-v2",
        "Library/Caches/mbx/shims",
        "Library/Caches/mbx/cargo-install",
    ] {
        assert!(
            READ_ONLY_INSIDE_TOOL_LOCATIONS.contains(&executed),
            "{executed}"
        );
    }
    // Assert: nothing an unsandboxed command executes from is writable to write-restricted.
    for executed in [
        ".rustup",
        ".cargo",
        ".cargo/bin",
        "Library/pnpm",
        "Library/pnpm/global",
        ".npm",
        ".npm/_npx",
        ".cache",
        ".cache/pre-commit",
        ".local/share/mise",
        ".gradle",
        ".m2",
    ] {
        assert!(
            !RESTRICTED_TOOL_LOCATIONS.contains(&executed),
            "{executed} must stay read-only for write-restricted"
        );
    }
}

#[tokio::test]
async fn only_owned_private_pnpm_locks_are_granted() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = tempfile::tempdir().unwrap();
    let uid = current_effective_uid();
    let expected = [
        "pnpm-store-operation-locks",
        "pnpm-dir-locks",
        "pnpm-verify-deps-install-locks",
        "pnpm-modules-swaps",
    ]
    .map(|name| root.path().join(format!("{name}-{uid}")));
    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o755)).unwrap();
    symlink(&elsewhere, &expected[0]).unwrap();
    std::fs::create_dir(&expected[1]).unwrap();
    std::fs::set_permissions(&expected[1], std::fs::Permissions::from_mode(0o755)).unwrap();
    let grants = verified_pnpm_lock_directories(root.path(), uid).await;
    assert_eq!(grants, &expected[1..]);
    for path in grants {
        assert_eq!(
            std::fs::symlink_metadata(path)
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o700
        );
    }
    assert_eq!(
        std::fs::metadata(elsewhere).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert!(
        verified_pnpm_lock_directories(root.path(), uid.wrapping_add(1))
            .await
            .is_empty()
    );
}
