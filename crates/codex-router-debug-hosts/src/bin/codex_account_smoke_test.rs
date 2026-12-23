#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use invariants::{fingerprint, routers, verify_processes};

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
fn state_root_rejects_aliases_and_fingerprint_detects_same_size_edits() {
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
    let path = codex.join("auth.json");
    assert!(fingerprint(&path).unwrap().is_none());
    std::fs::write(&path, b"one").unwrap();
    let before = fingerprint(&path).unwrap();
    std::fs::write(&path, b"two").unwrap();
    assert!(before != fingerprint(&path).unwrap());
}
