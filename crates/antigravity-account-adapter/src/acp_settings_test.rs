use super::*;
use crate::test_fixtures::{oauth_profile, private_root};
use std::os::unix::fs::{PermissionsExt, symlink};

fn manager() -> (tempfile::TempDir, AntigravityHomeManager) {
    let (dir, root, default_gemini) = private_root();
    (
        dir,
        AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap(),
    )
}

#[test]
fn outbound_permission_is_added_once_and_other_rules_survive() {
    let (_dir, homes) = manager();
    let profile = oauth_profile(1, 1);
    homes.sync_profile(&profile).unwrap();
    let settings_path = homes
        .home_paths(&profile)
        .unwrap()
        .app_data_dir
        .join("settings.json");
    let written: Value = serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
    assert_eq!(written, json!({"permissions": {"allow": ["read_url(*)"]}}));
    let inode = fs::metadata(&settings_path).unwrap().ino();
    homes.sync_profile(&profile).unwrap();
    assert_eq!(fs::metadata(&settings_path).unwrap().ino(), inode);
    fs::write(
        &settings_path,
        br#"{"theme":"dark","permissions":{"allow":["run_shell(ls)"],"deny":["x"]}}"#,
    )
    .unwrap();
    homes.sync_profile(&profile).unwrap();
    let merged: Value = serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
    assert_eq!(
        merged,
        json!({"theme": "dark", "permissions": {
            "allow": ["run_shell(ls)", "read_url(*)"], "deny": ["x"]}})
    );
    let directory = settings_path.parent().unwrap();
    let leftovers: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn linked_settings_merge_locally_while_malformed_settings_are_refused() {
    let (dir, homes) = manager();
    let profile = oauth_profile(1, 1);
    let settings_path = homes
        .prepare_chain(&profile)
        .unwrap()
        .app_data_dir
        .join("settings.json");
    let elsewhere = dir.path().join("elsewhere.json");
    fs::write(&elsewhere, b"{}").unwrap();
    symlink(&elsewhere, &settings_path).unwrap();
    homes.sync_profile(&profile).unwrap();
    assert!(
        fs::read_to_string(&settings_path)
            .unwrap()
            .contains("read_url(*)")
    );
    assert_eq!(fs::read(&elsewhere).unwrap(), b"{}");
    fs::remove_file(&settings_path).unwrap();
    for bad in [
        &b"not json"[..],
        b"[]",
        br#"{"permissions":[]}"#,
        br#"{"permissions":{"allow":"read_url(*)"}}"#,
    ] {
        fs::write(&settings_path, bad).unwrap();
        assert!(
            homes.sync_profile(&profile).is_err(),
            "{}",
            String::from_utf8_lossy(bad)
        );
        assert_eq!(fs::read(&settings_path).unwrap(), bad);
    }
    fs::write(&settings_path, b"{}").unwrap();
    fs::hard_link(&settings_path, dir.path().join("second-name.json")).unwrap();
    homes.sync_profile(&profile).unwrap();
    assert_eq!(
        fs::read(dir.path().join("second-name.json")).unwrap(),
        b"{}"
    );
}

#[test]
fn only_router_cache_directories_are_pruned() {
    let (dir, homes) = manager();
    let profile = oauth_profile(1, 1);
    assert_eq!(
        homes.prune_stale_router_mcp_cache_dirs(&profile).unwrap(),
        0
    );
    let mcp = homes.home_paths(&profile).unwrap().app_data_dir.join("mcp");
    fs::create_dir(&mcp).unwrap();
    fs::set_permissions(&mcp, fs::Permissions::from_mode(0o700)).unwrap();
    for name in [
        "router-session_0123abcd",
        "router-coordination_deadbeef",
        "router-workspace_00000000",
        "agent-router-connectors_0011aabb",
    ] {
        fs::create_dir(mcp.join(name)).unwrap();
        fs::write(mcp.join(name).join("tools.json"), b"{}").unwrap();
    }
    for keep in [
        "router-session_ABCDEF01",
        "router-session_0123abc",
        "other-server_0123abcd",
        "router-session",
    ] {
        fs::create_dir(mcp.join(keep)).unwrap();
    }
    fs::write(mcp.join("router-session_aaaaaaaa"), b"a file").unwrap();
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), b"keep").unwrap();
    symlink(&outside, mcp.join("router-workspace_bbbbbbbb")).unwrap();
    assert_eq!(
        homes.prune_stale_router_mcp_cache_dirs(&profile).unwrap(),
        4
    );
    let mut left: Vec<_> = fs::read_dir(&mcp)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [
            "other-server_0123abcd",
            "router-session",
            "router-session_0123abc",
            "router-session_ABCDEF01",
            "router-session_aaaaaaaa",
            "router-workspace_bbbbbbbb",
        ]
    );
    assert_eq!(fs::read(outside.join("keep")).unwrap(), b"keep");
    fs::remove_dir_all(&mcp).unwrap();
    symlink(&outside, &mcp).unwrap();
    assert!(homes.prune_stale_router_mcp_cache_dirs(&profile).is_err());
    assert!(outside.join("keep").exists());
}
