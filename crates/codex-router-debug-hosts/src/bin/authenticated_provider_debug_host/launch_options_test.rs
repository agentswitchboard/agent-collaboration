use super::*;
#[test]
fn exclusive_provider_and_run_directory() {
    let base = ["host", "--run-directory", "/tmp/route-a"];
    assert!(Arguments::try_parse_from(base).is_err());
    let cursor = ["--cursor-acp-executable", "/bin/sh"];
    assert!(Arguments::try_parse_from([base.as_slice(), &cursor].concat()).is_ok());
    for extra in [
        ["--resume-run-directory", "/tmp/old"],
        ["--claude-acp-executable", "/bin/sh"],
    ] {
        assert!(Arguments::try_parse_from([base.as_slice(), &cursor, &extra].concat()).is_err());
    }
}
#[test]
fn protected_ports_and_production_root_are_refused() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(".codex-router");
    std::fs::create_dir(&root).unwrap();
    for port in [0, 8787, 8788, 19741, 19742, 19743, 43127, 18821] {
        let args = Arguments::try_parse_from([
            "host",
            "--run-directory",
            "/tmp/route-a",
            "--claude-acp-executable",
            "/bin/sh",
            "--router-binary",
            "/bin/sh",
            "--proxy-root",
            root.to_str().unwrap(),
            "--port",
            &port.to_string(),
        ])
        .unwrap();
        let error = args
            .validate(home.path(), Some("/bin/sh".into()))
            .err()
            .unwrap()
            .to_string();
        assert!(
            error.contains(if port == 18821 {
                "separate from normal state"
            } else {
                "protected port"
            }),
            "{error}"
        );
    }
}

fn private_profile() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn antigravity_args(profile: &Path) -> Vec<String> {
    vec![
        "host".into(),
        "--run-directory".into(),
        "/tmp/route-a".into(),
        "--antigravity-acp-executable".into(),
        "/bin/sh".into(),
        "--antigravity-profile-home".into(),
        profile.display().to_string(),
    ]
}

#[test]
fn antigravity_requires_an_exclusive_executable_and_profile_pair() {
    let root = private_profile();
    let path = root.path().canonicalize().unwrap();
    let base = antigravity_args(&path);
    let options = Arguments::try_parse_from(&base)
        .unwrap()
        .validate(&path, None)
        .unwrap();
    assert_eq!(options.harness(), "antigravity");
    assert_eq!(options.antigravity_home(), Some(path.as_path()));
    assert!(options.proxy().is_none());
    assert!(Arguments::try_parse_from(&base[..5]).is_err());
    assert!(Arguments::try_parse_from([&base[..3], &base[5..]].concat()).is_err());
    for extra in [
        ["--claude-acp-executable", "/bin/sh"],
        ["--cursor-acp-executable", "/bin/sh"],
        ["--proxy-root", "/tmp"],
        ["--router-binary", "/bin/sh"],
        ["--port", "3000"],
        ["--cursor-acp-arguments", "other"],
        ["--claude-acp-arguments", "other"],
        ["--resume-run-directory", "/tmp/resume"],
        ["--antigravity-acp-arguments", "other"],
    ] {
        assert!(
            Arguments::try_parse_from(base.iter().map(String::as_str).chain(extra)).is_err(),
            "{extra:?}"
        );
    }
}

#[test]
fn profile_must_be_canonical_private_and_separate() {
    use std::os::unix::fs::{DirBuilderExt, symlink};
    let root = tempfile::tempdir().unwrap();
    let home = root.path().canonicalize().unwrap();
    let protected = home.join(".codex-router");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&protected)
        .unwrap();
    let alias = home.join("alias");
    symlink(&home, &alias).unwrap();
    let loose = home.join("loose");
    std::fs::create_dir(&loose).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o755)).unwrap();
    for path in [
        alias,
        loose,
        protected,
        home.join("missing"),
        "relative".into(),
        "/bin/sh".into(),
        "/private/tmp/route-a/home".into(),
    ] {
        assert!(
            Arguments::try_parse_from(antigravity_args(&path))
                .unwrap()
                .validate(&home, None)
                .is_err()
        );
    }
}

#[tokio::test]
async fn signed_in_profile_enrolls_once_and_resume_keeps_the_account() {
    let clock = router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH);
    for signed_in in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let profile = private_profile();
        let home = profile.path().canonicalize().unwrap();
        let executable = root.path().join("status-agent");
        node_test_fixture::write_node_fixture(
            &executable,
            "antigravity-login-status.ts",
            &serde_json::json!(signed_in),
        )
        .unwrap();
        let mut args = antigravity_args(&home);
        args[4] = executable.display().to_string();
        let mut options = Arguments::try_parse_from(args)
            .unwrap()
            .validate(root.path(), None)
            .unwrap();
        options.run = root.path().canonicalize().unwrap();
        std::fs::create_dir(options.router_root()).unwrap();
        let result = crate::antigravity_enrollment::prepare_profile(&options, &clock).await;
        let path = codex_router_state::provider_proxy_database_path(&options.router_root());
        let store = codex_router_state::sqlite::AsyncSqliteStateStore::open(&path)
            .await
            .unwrap();
        let rows = store.antigravity_accounts().await.unwrap();
        store.close().await.unwrap();
        options.mode = LaunchMode::Resume;
        if !signed_in {
            assert!(result.unwrap_err().to_string().contains("not signed in"));
            assert!(rows.is_empty());
            assert!(
                crate::antigravity_enrollment::prepare_profile(&options, &clock)
                    .await
                    .is_err()
            );
            continue;
        }
        result.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].profile_home.path(), home);
        let (binding, child) = crate::launch_provider(&options).unwrap();
        assert!(child.is_none());
        assert_eq!(binding.antigravity_root, Some(options.router_root()));
        assert_eq!(String::from(binding.endpoint_id), "antigravity-local");
        std::fs::rename(&executable, root.path().join("unused")).unwrap();
        crate::antigravity_enrollment::prepare_profile(&options, &clock)
            .await
            .unwrap();
        let store = codex_router_state::sqlite::AsyncSqliteStateStore::open(&path)
            .await
            .unwrap();
        let after = store.antigravity_accounts().await.unwrap();
        store.close().await.unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].account_id, rows[0].account_id);
    }
}
