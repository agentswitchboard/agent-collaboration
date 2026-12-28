use super::*;
use std::os::unix::fs::symlink;

const KEPT: [&str; 6] = [
    "provider-proxy.sqlite",
    "provider-proxy.sqlite-wal",
    "secrets/local_router_token.secret",
    "antigravity-accounts/profile",
    "preview-accounts-root-v1",
    "settings.jsonc",
];

fn write(root: &Path, name: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, b"last run").unwrap();
}

#[test]
fn a_second_run_keeps_the_accounts_and_clears_the_enrollment() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let first = prepare_root(root).unwrap();
    let run_files = [
        "credentials.sqlite",
        "credentials.sqlite-wal",
        "credentials.sqlite-shm",
        "machine_local.sqlite",
        "provider-operations.sqlite",
        "session-log.sqlite",
        "agent-communication/service.json",
        "preview-session-custody/store-id",
        "mcp-tokens/session-0.token",
        "host.sock",
    ];
    for name in KEPT.into_iter().chain(run_files) {
        write(root, name);
    }
    drop(first);

    let _second = prepare_root(root).unwrap();

    for name in KEPT {
        assert_eq!(fs::read(root.join(name)).unwrap(), b"last run", "{name}");
    }
    for name in run_files {
        assert!(!root.join(name).exists(), "{name} survived");
    }
}

#[test]
fn a_root_in_use_is_refused_before_anything_is_cleared() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let running = prepare_root(root).unwrap();
    write(root, "credentials.sqlite");
    assert!(prepare_root(root).is_err(), "a second preview Host");
    assert!(root.join("credentials.sqlite").exists());
    drop(running);

    let host_lock = File::create(root.join(HOST_LOCK)).unwrap();
    host_lock.try_lock().unwrap();
    assert!(prepare_root(root).is_err(), "an ordinary Host");
    assert!(root.join("credentials.sqlite").exists());
}

#[test]
fn a_linked_run_folder_never_leads_the_reset_outside() {
    let folder = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    write(elsewhere.path(), "kept");
    symlink(elsewhere.path(), folder.path().join("agent-communication")).unwrap();
    assert!(prepare_root(folder.path()).is_err());
    assert!(elsewhere.path().join("kept").exists());
}

#[test]
fn an_encrypted_secret_store_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let secrets = folder.path().join("secrets");
    fs::DirBuilder::new().mode(0o700).create(&secrets).unwrap();
    // What an ordinary Router keeps beside its sealed credentials.
    fs::write(secrets.join("store-id"), uuid::Uuid::now_v7().to_string()).unwrap();
    assert!(prepare_root(folder.path()).is_err());
}

#[tokio::test]
async fn the_runs_custody_never_asks_the_login_keychain() {
    use codex_router_secret_store::data_key_custody::{DataKeyCreation, DataKeyCustody as _};
    let folder = tempfile::tempdir().unwrap();
    let prepared = prepare_root(folder.path()).unwrap();
    // This build refuses the platform Keychain, so only the injected key can answer.
    prepared
        .custody
        .load(DataKeyCreation::MayCreate)
        .await
        .unwrap();
    assert!(
        folder
            .path()
            .join(SESSION_CUSTODY)
            .join("store-id")
            .exists()
    );
    assert!(!folder.path().join("secrets/store-id").exists());
}
