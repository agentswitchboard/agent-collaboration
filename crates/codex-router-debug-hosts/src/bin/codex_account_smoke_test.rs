#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use invariants::{fingerprint, routers, verify_processes};
use std::fs;

#[test]
fn process_guard_checks_birth_even_when_pid_is_reused() {
    let text = "  89 Tue Dec  1 11:12:13 2026 /bin/codex-router host --port 19741\n90 Tue Dec  1 11:12:13 2026 codex-router serve\n91 Tue Dec  1 11:12:13 2026 grep codex-router host";
    let before = routers(text);
    assert_eq!(before.len(), 2);
    verify_processes(&before, &before).unwrap();
    for other in [
        "",
        &text.replace("89", "88"),
        &text.replace("11:12", "11:13"),
    ] {
        assert!(verify_processes(&before, &routers(other)).is_err());
    }
}
#[test]
fn native_provider_and_proxy_refusal() {
    native_config(&json!({"config":{"model_provider":"openai"}})).unwrap();
    for config in [
        json!({}),
        json!({"config":{"model_provider":"codex-router"}}),
        json!({"config":{"model_providers":{"other":{"url":"http://127.0.0.1:19741"}}}}),
    ] {
        assert!(native_config(&config).is_err());
    }
}
#[test]
fn state_root_rejects_aliases_and_protected_directories() {
    let home = tempfile::tempdir().unwrap();
    let codex = home.path().join(".codex");
    std::fs::create_dir(&codex).unwrap();
    let alias = home.path().join("alias");
    std::os::unix::fs::symlink(&codex, &alias).unwrap();
    for path in [
        alias.join("child"),
        codex.clone(),
        home.path().join(".codex-router"),
        home.path().join(".codex-router-debug"),
    ] {
        assert!(isolated_root(&path, home.path(), &codex).is_err());
    }
}

#[test]
fn snapshot_detects_auth_changes_even_when_size_and_mtime_match() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("auth.json");
    let snapshot = || {
        Snapshot::for_test(
            routers("89 Tue Dec  1 11:12:13 2026 /bin/codex-router host"),
            fingerprint(&path).unwrap(),
        )
    };
    assert!(fingerprint(&path).unwrap().is_none());
    let missing = snapshot();
    fs::write(&path, b"one").unwrap();
    let original = snapshot();
    assert_eq!(original.verify(&snapshot()).unwrap(), 1);
    assert!(missing.verify(&original).is_err());

    let metadata = fs::metadata(&path).unwrap();
    let before_modified = metadata.modified().unwrap();
    let before = fingerprint(&path).unwrap();
    fs::write(&path, b"two").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(before_modified)
        .unwrap();
    let after = fs::metadata(&path).unwrap();
    assert_eq!(after.modified().unwrap(), before_modified);
    assert_eq!(after.len(), metadata.len());
    assert_eq!(after.ino(), metadata.ino());
    assert!(
        before != fingerprint(&path).unwrap(),
        "SHA-512 must distinguish equal metadata"
    );
    let rewritten = snapshot();
    assert!(original.verify(&rewritten).is_err());

    fs::remove_file(&path).unwrap();
    assert!(rewritten.verify(&snapshot()).is_err());
}
