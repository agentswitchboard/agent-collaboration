#![deny(clippy::wildcard_enum_match_arm)]
use serde_json::Value;
use std::{os::unix::fs::PermissionsExt, process::Command};
use switchboard_account_contracts::{AccountProfileId, AccountProfileStorePort};

#[tokio::test]
async fn compiled_harness_account_floor_persists_and_refuses_out_of_range_without_writing() {
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(".")
        .unwrap();
    let root = std::path::Path::new(dir.path().file_name().unwrap());
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_codex-router"))
            .arg("harness-account")
            .args(args)
            .arg("--router-root")
            .arg(root)
            .arg("--json")
            .env("HOME", dir.path())
            .output()
            .unwrap()
    };
    let ok = |args: &[&str]| {
        let out = run(args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let owner = String::from(AccountProfileId::new_v7(1, [2; 10]));
    let row = ok(&[
        "codex",
        "add",
        "--label",
        "alpha",
        "--owner-person-id",
        &owner,
    ]);
    let id = row["profile_id"].as_str().unwrap();
    let key = AccountProfileId::try_from(id.to_owned()).unwrap();
    let store =
        switchboard_account_store::AccountStore::open(&root.join("harness-accounts.sqlite"))
            .await
            .unwrap();
    assert_eq!(ok(&["codex", "list"])[0], row);
    for (action, status) in [
        ("disable", "Disabled"),
        ("enable", "Enabled"),
        ("drain", "Draining"),
    ] {
        assert_eq!(
            ok(&["codex", action, "--profile", id])["admin_status"],
            status
        );
    }
    for value in [0, 1500, 1200] {
        assert_eq!(
            ok(&["floor", id, &value.to_string()])["weekly_quota_floor_bps"],
            value
        );
        assert_eq!(
            store
                .load_profile(key)
                .await
                .unwrap()
                .unwrap()
                .weekly_quota_floor_bps
                .unwrap()
                .as_bps(),
            value
        );
    }
    let bad = run(&["floor", id, "1501"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("0..=1500"));
    assert_eq!(
        ok(&["codex", "status", "--profile", id])["weekly_quota_floor_bps"],
        1200
    );
    assert!(ok(&["floor", id, "clear"])["weekly_quota_floor_bps"].is_null());
    assert_eq!(
        store
            .load_profile(key)
            .await
            .unwrap()
            .unwrap()
            .weekly_quota_floor_bps,
        None
    );
    assert_eq!(
        ok(&["codex", "retire", "--profile", id])["admin_status"],
        "Retired"
    );
}
