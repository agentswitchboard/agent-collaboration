use super::*;
use std::os::unix::fs::symlink;

#[test]
fn preview_claude_proxy_needs_an_sdk_module_and_no_adapter_arguments() {
    let mut entry = ProviderConfigurationEntry {
        enabled: true,
        executable: Some("/preview/node-wrapper".into()),
        arguments: Vec::new(),
        sdk_path: None,
        cache_warm: None,
    };
    let bridge = McpStdioBridge {
        executable: "/router".into(),
        arguments: Vec::new(),
    };
    let startup = |entry: &ProviderConfigurationEntry| {
        provider_startup(
            ProviderKind::ClaudeCode,
            entry,
            Path::new("/preview"),
            &bridge,
        )
        .unwrap()
    };
    assert!(matches!(
        startup(&entry),
        ExternalProviderStartup::Unavailable { .. }
    ));
    entry.sdk_path = Some("/preview/sdk.mjs".into());
    let ExternalProviderStartup::Launch(binding) = startup(&entry) else {
        panic!("expected SDK launch")
    };
    assert_eq!(
        binding.launch.executable,
        Path::new("/preview/node-wrapper")
    );
    assert!(binding.launch.arguments.is_empty());
    assert_eq!(
        binding.launch.environment,
        [(
            "SWITCHBOARD_CLAUDE_SDK_PATH".to_owned(),
            "/preview/sdk.mjs".to_owned()
        )]
    );
    entry.arguments.push("acp".into());
    assert!(matches!(
        startup(&entry),
        ExternalProviderStartup::Unavailable { .. }
    ));
}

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
    let credentials = folder.path().join("credentials.sqlite");
    fs::write(&credentials, b"keep-me").unwrap();
    assert!(prepare_root(folder.path()).is_err());
    assert_eq!(fs::read(credentials).unwrap(), b"keep-me");
    assert!(elsewhere.path().join("kept").exists());
}

#[test]
fn invalid_run_files_preserve_earlier_databases() {
    for name in ["machine_local.sqlite-wal", "host.sock"] {
        let folder = tempfile::tempdir().unwrap();
        let credentials = folder.path().join("credentials.sqlite");
        fs::write(&credentials, b"keep-me").unwrap();
        let target = folder.path().join(name);
        symlink(&credentials, &target).unwrap();
        assert!(prepare_root(folder.path()).is_err());
        assert_eq!(fs::read(&credentials).unwrap(), b"keep-me");
        fs::remove_file(&target).unwrap();
        fs::create_dir(target).unwrap();
        assert!(prepare_root(folder.path()).is_err());
        assert_eq!(fs::read(credentials).unwrap(), b"keep-me");
    }
}

#[test]
fn an_encrypted_secret_store_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let secrets = folder.path().join("secrets");
    fs::DirBuilder::new().mode(0o700).create(&secrets).unwrap();
    // What an ordinary Router keeps beside its sealed credentials.
    fs::write(secrets.join("store-id"), uuid::Uuid::now_v7().to_string()).unwrap();
    let credentials = folder.path().join("credentials.sqlite");
    fs::write(&credentials, b"keep-me").unwrap();
    assert!(prepare_root(folder.path()).is_err());
    assert_eq!(fs::read(credentials).unwrap(), b"keep-me");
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

#[tokio::test]
async fn only_resume_preserves_the_run_key_and_database() {
    use codex_router_secret_store::{
        data_key_custody::{DataKeyCreation, DataKeyCustody as _},
        session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
    };
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let prepared = prepare_root(root).unwrap();
    write(root, "credentials.sqlite");
    let path = root.join(SESSION_CUSTODY).join(RUN_KEY_FILE);
    let key = fs::read(&path).unwrap();
    assert_eq!(key.len(), 32);
    assert_eq!(path.symlink_metadata().unwrap().mode() & 0o7777, 0o600);
    prepared
        .custody
        .load(DataKeyCreation::MayCreate)
        .await
        .unwrap();
    let context = SessionSecretContext::new(
        "019a0000-0000-7000-8000-000000000011",
        "019a0000-0000-7000-8000-000000000033",
        "agent-session-1",
        "019a0000-0000-7000-8000-000000000044",
    )
    .unwrap();
    let secret = SessionSecret::copy_from("preview").unwrap();
    let sealed = SessionSecretSealer::load(&prepared.custody)
        .await
        .unwrap()
        .seal(&context, &secret)
        .unwrap();
    assert!(prepare_root_resume(root).is_err());
    drop(prepared);

    let resumed = prepare_root_resume(root).unwrap();
    let sealer = SessionSecretSealer::load(&resumed.custody).await.unwrap();
    assert!(sealer.open(&context, &sealed).is_ok());
    assert_eq!(
        fs::read(root.join("credentials.sqlite")).unwrap(),
        b"last run"
    );
    drop(resumed);

    let _fresh = prepare_root(root).unwrap();
    assert!(fs::read(path).unwrap() != key);
    assert!(!root.join("credentials.sqlite").exists());
}

#[test]
fn resume_refuses_missing_or_linked_files_and_invalid_keys() {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    drop(prepare_root(root).unwrap());
    let db = root.join("credentials.sqlite");
    let key = root.join(SESSION_CUSTODY).join(RUN_KEY_FILE);
    assert!(prepare_root_resume(root).is_err());
    symlink(&key, &db).unwrap();
    assert!(prepare_root_resume(root).is_err());
    fs::remove_file(&db).unwrap();
    fs::write(&db, [1; 32]).unwrap();
    fs::set_permissions(&db, fs::Permissions::from_mode(0o600)).unwrap();
    for size in [31, 33] {
        fs::write(&key, vec![1; size]).unwrap();
        assert!(prepare_root_resume(root).is_err());
    }
    fs::write(&key, [1; 32]).unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(prepare_root_resume(root).is_err());
    fs::remove_file(&key).unwrap();
    assert!(prepare_root_resume(root).is_err());
    symlink(&db, &key).unwrap();
    assert!(prepare_root_resume(root).is_err());
}

#[test]
fn codex_login_uses_only_a_bounded_nonempty_override_and_never_replaces_a_login() {
    let fixture = crate::launch_options::tests::Fixture::new();
    let token = fixture.path("token");
    fs::write(&token, "").unwrap();
    let flags = [
        "--codex-proxy-port",
        "18992",
        "--codex-token-file",
        token.to_str().unwrap(),
    ];
    let launch = fixture.launch_with(None, false, &flags).unwrap();
    let login = launch.codex_home.join("auth.json");
    for invalid in [String::new(), " \n".to_owned(), "x".repeat(4097)] {
        fs::write(&token, invalid).unwrap();
        assert!(write_codex_login(&launch).is_err());
        assert!(!login.exists());
    }
    fs::write(&token, "  preview-token\n").unwrap();
    write_codex_login(&launch).unwrap();
    assert_eq!(login.metadata().unwrap().mode() & 0o7777, 0o600);
    fs::write(&token, "replacement").unwrap();
    assert!(write_codex_login(&launch).is_err());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(login).unwrap()).unwrap(),
        serde_json::json!({ "OPENAI_API_KEY": "preview-token" })
    );
}

#[test]
fn preview_keeps_all_provider_launches_and_work_roots_with_retired_settings() {
    let fixture = crate::launch_options::tests::Fixture::new();
    let launch = fixture.launch_with(None, false, &[]).unwrap();
    let bridge = McpStdioBridge {
        executable: "/router".into(),
        arguments: Vec::new(),
    };
    for retired in [None, Some(false), Some(true)] {
        let mut section = serde_json::json!({
            "version":1, "workRoots":["/srv/source"],"extraWorkRoots":["/srv/extra"],
            "providers":{
                "claude":{"enabled":true,"arguments":[],"sdkPath":"/opt/fixture/sdk"},
                "cursor":{"enabled":true,"arguments":["acp"]},
                "antigravity":{"enabled":true,"arguments":["acp"]}
            }
        });
        if let Some(value) = retired {
            section["harnessAccountsV2"] = serde_json::json!(value);
        }
        fs::write(
            launch.router_root.join("settings.jsonc"),
            serde_json::json!({"providers":section}).to_string(),
        )
        .unwrap();
        let startups = provider_startups(&launch, &bridge).unwrap();
        assert_eq!(startups.len(), 3);
        for (startup, provider) in startups.iter().zip([
            ProviderKind::ClaudeCode,
            ProviderKind::Cursor,
            ProviderKind::Antigravity,
        ]) {
            let ExternalProviderStartup::Launch(binding) = startup else {
                panic!("expected {provider:?} launch")
            };
            assert_eq!(binding.provider(), provider);
            assert_eq!(
                binding.work_roots,
                [
                    std::path::PathBuf::from("/srv/source"),
                    std::path::PathBuf::from("/srv/extra")
                ]
            );
            if provider == ProviderKind::ClaudeCode {
                assert!(
                    binding
                        .launch
                        .environment
                        .iter()
                        .any(|(name, value)| name == "SWITCHBOARD_CLAUDE_SDK_PATH"
                            && value == "/opt/fixture/sdk")
                );
            }
        }
    }
}
