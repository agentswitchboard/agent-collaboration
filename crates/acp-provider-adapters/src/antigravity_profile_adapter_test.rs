use super::{
    NativeAntigravityCli, ProbeUnavailable, ensure_profile_acp_settings, parse_status, parse_usage,
    prune_session_process_logs, prune_stale_router_mcp_cache_dirs,
};
use std::{fs, path::Path};

#[test]
fn signed_in_status_accepts_the_native_period_without_changing_the_principal() {
    let principal = parse_status("Signed in as alice@example.com (Google OAuth).\n").unwrap();
    assert_eq!(principal.as_deref(), Some("alice@example.com"));
    assert!(parse_status("not signed in").unwrap().is_none());
    for invalid in [
        "Signed in as  (Google OAuth).",
        "Signed in as two words (Google OAuth).",
        "Signed in as fixture (Google OAuth)..",
    ] {
        assert!(matches!(parse_status(invalid), Err(ProbeUnavailable)));
    }
}

fn usage_envelope(gemini_buckets: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "conversation_id": "",
        "status": "SUCCESS",
        "response": "...",
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {"name": "Gemini Models", "buckets": gemini_buckets},
                    {"name": "Claude and GPT models", "buckets": [
                        {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 1},
                        {"id": "3p-5h", "window": "5h", "remaining_fraction": 1}
                    ]}
                ]
            }
        }
    })
}

#[test]
fn native_usage_preserves_exhausted_and_disabled_windows() {
    let report = usage_envelope(serde_json::json!([
        {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0,
         "reset_time": "2026-12-12T21:52:32Z"},
        {"id": "gemini-5h", "window": "5h", "disabled": true, "remaining_fraction": 1}
    ]));
    let usage = parse_usage(&serde_json::to_vec(&report).unwrap()).unwrap();
    let gemini = usage.gemini.unwrap();
    assert_eq!(gemini.len(), 2);
    assert_eq!(gemini[0].remaining_fraction, 0.0);
    assert_eq!(
        gemini[0].reset_time,
        Some("2026-12-12T21:52:32Z".parse().unwrap())
    );
    assert!(!gemini[0].disabled);
    assert_eq!(gemini[1].id, "gemini-5h");
    assert!(gemini[1].disabled);
    let third_party = usage.third_party.unwrap();
    assert_eq!(third_party.len(), 2);
    assert!(
        third_party
            .iter()
            .all(|bucket| bucket.remaining_fraction == 1.0)
    );
}

#[test]
fn native_usage_preserves_fractional_headroom_and_reset_times() {
    let report = usage_envelope(serde_json::json!([
        {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.8624428510665894,
         "reset_time": "2026-12-18T13:07:04Z"},
        {"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.9636653661727905,
         "reset_time": "2026-12-12T09:07:04Z"}
    ]));
    let usage = parse_usage(&serde_json::to_vec(&report).unwrap()).unwrap();
    let gemini = usage.gemini.unwrap();
    assert_eq!(gemini.len(), 2);
    assert_eq!(gemini[0].remaining_fraction, 0.8624428510665894);
    assert_eq!(
        gemini[0].reset_time,
        Some("2026-12-18T13:07:04Z".parse().unwrap())
    );
    assert_eq!(gemini[1].remaining_fraction, 0.9636653661727905);
    assert_eq!(
        gemini[1].reset_time,
        Some("2026-12-12T09:07:04Z".parse().unwrap())
    );
    assert!(gemini.iter().all(|bucket| !bucket.disabled));
}

#[test]
fn only_successful_usage_commands_supply_quota() {
    let mut report = usage_envelope(serde_json::json!([]));
    report["status"] = "ERROR".into();
    assert!(matches!(
        parse_usage(&serde_json::to_vec(&report).unwrap()),
        Err(ProbeUnavailable)
    ));
    report["status"] = "SUCCESS".into();
    report["command"]["name"] = "other".into();
    assert!(matches!(
        parse_usage(&serde_json::to_vec(&report).unwrap()),
        Err(ProbeUnavailable)
    ));
}

#[test]
fn status_and_usage_are_bounded_to_the_native_format() {
    assert_eq!(
        parse_status("Signed in as fixture (Google OAuth)\n")
            .unwrap()
            .as_deref(),
        Some("fixture")
    );
    assert!(parse_status("Error: not signed in").unwrap().is_none());
    assert!(parse_status("Signed in as ").is_err());
    let usage=parse_usage(br#"{"groups":[{"buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0,"reset_time":"2026-12-12T21:52:32Z"},{"id":"gemini-5h","window":"5h","remaining_fraction":1,"disabled":true}]}]}"#).unwrap();
    let gemini = usage.gemini.unwrap();
    assert_eq!(gemini[0].remaining_fraction, 0.0);
    assert!(gemini[1].disabled);
    assert!(usage.third_party.is_none());
    assert!(
        parse_usage(
            br#"[{"buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":2}]}]"#
        )
        .is_err()
    );
}

#[test]
fn acp_launch_uses_the_host_home_from_the_environment() {
    let launch = NativeAntigravityCli {
        executable: "agy".into(),
    }
    .launch(std::path::Path::new("/fixture"))
    .unwrap();
    assert!(matches!(
        launch.env_policy,
        acp_client_runtime::LaunchEnvPolicy::ClearAndAllowlist
    ));
    assert!(
        launch
            .environment
            .contains(&("HOME".into(), std::env::var("HOME").unwrap()))
    );
}

fn fixture_cli() -> NativeAntigravityCli {
    NativeAntigravityCli {
        executable: "agy".into(),
    }
}

#[test]
fn acp_routes_each_profile_relative_to_the_host_gemini_directory() {
    let host = Path::new("/Users/alice");
    for (profile, relative) in [
        (
            "/Users/alice/.codex-router/antigravity-accounts/a1/home",
            "../.codex-router/antigravity-accounts/a1/home/.gemini/antigravity-cli",
        ),
        (
            "/tmp/fixture",
            "../../../tmp/fixture/.gemini/antigravity-cli",
        ),
        ("/Users/alice", "antigravity-cli"),
        (
            "/Users/./alice/discard/../profile",
            "../profile/.gemini/antigravity-cli",
        ),
    ] {
        let launch = fixture_cli()
            .launch_with_host_home(Path::new(profile), host)
            .unwrap();
        assert_eq!(
            launch.env_policy,
            acp_client_runtime::LaunchEnvPolicy::ClearAndAllowlist
        );
        assert_eq!(
            launch.arguments,
            [
                "acp",
                "--process-per-session",
                "--gemini-dir",
                "/Users/alice/.gemini",
                "--app-data-dir",
                relative,
                "--disable-telemetry",
                "--log-file",
                &format!("{profile}/acp.log")
            ]
        );
        let mut expected = vec![
            ("HOME".into(), "/Users/alice".into()),
            ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "1".into()),
        ];
        for key in [
            "PATH",
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
            "TERM",
            "TMPDIR",
            "USER",
            "LOGNAME",
            "SHELL",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "XDG_STATE_HOME",
            "CARGO_HOME",
            "RUSTUP_HOME",
            "DEVELOPER_DIR",
            "SSH_AUTH_SOCK",
        ] {
            if let Ok(value) = std::env::var(key) {
                expected.push((key.into(), value));
            }
        }
        let mut actual = launch.environment;
        actual.sort();
        expected.sort();
        assert_eq!(actual, expected);
    }
}

#[test]
fn acp_rejects_ambiguous_or_unrepresentable_paths() {
    let absolute = Path::new("/home");
    for invalid in [Path::new(""), Path::new("relative")] {
        assert!(
            fixture_cli()
                .launch_with_host_home(invalid, absolute)
                .is_err()
        );
        assert!(
            fixture_cli()
                .launch_with_host_home(absolute, invalid)
                .is_err()
        );
    }
    assert!(super::relative_path_between(absolute, Path::new("/home/./child/..")).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let invalid = Path::new(std::ffi::OsStr::from_bytes(b"/bad\xff"));
        assert!(
            fixture_cli()
                .launch_with_host_home(invalid, absolute)
                .is_err()
        );
        assert!(
            fixture_cli()
                .launch_with_host_home(absolute, invalid)
                .is_err()
        );
    }
}

#[test]
fn login_status_and_usage_keep_the_minimal_profile_environment() {
    let cli = fixture_cli();
    let profile = Path::new("/fixture");
    for (remote, expected) in [
        (true, vec!["login", "--no-browser"]),
        (false, vec!["login"]),
    ] {
        let login = cli.login_with_mode(profile, remote).unwrap();
        assert_eq!(login.get_args().collect::<Vec<_>>(), expected);
    }
    for command in [
        cli.login_with_mode(profile, true).unwrap(),
        cli.login(profile).unwrap(),
        cli.command(profile, &["login", "--status"]).unwrap(),
        cli.command(profile, &["usage", "--json"]).unwrap(),
    ] {
        let environment: std::collections::BTreeMap<_, _> = command.get_envs().collect();
        assert_eq!(
            environment[std::ffi::OsStr::new("HOME")],
            Some(profile.as_os_str())
        );
        assert_eq!(
            environment[std::ffi::OsStr::new("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")],
            Some("1".as_ref())
        );
        for key in environment.keys() {
            assert!(matches!(
                key.to_str().unwrap(),
                "HOME"
                    | "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"
                    | "PATH"
                    | "LANG"
                    | "LC_ALL"
                    | "TERM"
                    | "TMPDIR"
            ));
        }
    }
}

#[test]
fn acp_settings_create_private_files_and_preserve_existing_permissions_on_merge() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let directory = home.join(".gemini/antigravity-cli");
    let settings = directory.join("settings.json");
    let read_settings =
        || serde_json::from_slice::<serde_json::Value>(&fs::read(&settings).unwrap()).unwrap();

    ensure_profile_acp_settings(home).unwrap();
    assert_eq!(
        read_settings(),
        serde_json::json!({"permissions":{"allow":["read_url(*)"]}})
    );
    assert!(fs::read(&settings).unwrap().ends_with(b"\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&home.join(".gemini")), 0o700);
        assert_eq!(mode(&directory), 0o700);
        assert_eq!(mode(&settings), 0o600);
    }

    let original =
        r#"{"theme":"dark","permissions":{"deny":["a"],"ask":["b"],"allow":["c",{"key":1}]}}"#;
    fs::write(&settings, original).unwrap();
    let previous = home.join("previous");
    fs::hard_link(&settings, &previous).unwrap();
    ensure_profile_acp_settings(home).unwrap();
    assert_eq!(fs::read_to_string(previous).unwrap(), original);
    assert_eq!(
        read_settings(),
        serde_json::json!({
            "theme":"dark","permissions":{"deny":["a"],"ask":["b"],"allow":["c",{"key":1},"read_url(*)"]}
        })
    );
    assert_eq!(fs::read_dir(directory).unwrap().count(), 1);

    let compact = read_settings().to_string();
    fs::write(&settings, &compact).unwrap();
    ensure_profile_acp_settings(home).unwrap();
    assert_eq!(fs::read_to_string(settings).unwrap(), compact);
}

#[test]
fn acp_settings_refuse_invalid_contents_without_replacement() {
    assert!(ensure_profile_acp_settings(Path::new("relative")).is_err());
    let root = tempfile::tempdir().unwrap();
    let home = root.path().canonicalize().unwrap();
    let settings = home.join(".gemini/antigravity-cli/settings.json");
    fs::create_dir_all(&settings).unwrap();
    assert!(ensure_profile_acp_settings(&home).is_err());
    fs::remove_dir(&settings).unwrap();
    for invalid in [
        "{",
        "[]",
        "null",
        r#"{"permissions":null}"#,
        r#"{"permissions":{"allow":{}}}"#,
    ] {
        fs::write(&settings, invalid).unwrap();
        assert!(ensure_profile_acp_settings(&home).is_err(), "{invalid}");
        assert_eq!(fs::read_to_string(&settings).unwrap(), invalid);
    }
}

#[cfg(unix)]
#[test]
fn acp_settings_accept_a_symlinked_parent_above_the_profile_home() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("private");
    let parent = root.path().join("alias");
    fs::create_dir(&target).unwrap();
    symlink(&target, &parent).unwrap();
    let home = parent.join("profiles/home");

    ensure_profile_acp_settings(&home).unwrap();

    let actual_home = target.join("profiles/home");
    assert_eq!(
        fs::metadata(&actual_home).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let settings = fs::read(actual_home.join(".gemini/antigravity-cli/settings.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&settings).unwrap(),
        serde_json::json!({"permissions":{"allow":["read_url(*)"]}})
    );
}

#[cfg(unix)]
#[test]
fn acp_settings_refuse_symlinks_at_or_below_the_profile_home() {
    use std::os::unix::fs::symlink;
    for link in [
        "parent/home",
        "parent/home/.gemini",
        "parent/home/.gemini/antigravity-cli",
        "parent/home/.gemini/antigravity-cli/settings.json",
    ] {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let target = base.join("target");
        let path = base.join(link);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        if link.ends_with("settings.json") {
            fs::write(&target, "{}").unwrap();
        } else {
            fs::create_dir(&target).unwrap();
        }
        symlink(&target, &path).unwrap();
        assert!(
            ensure_profile_acp_settings(&base.join("parent/home")).is_err(),
            "{link}"
        );
        assert!(path.is_symlink());
        if target.is_file() {
            assert_eq!(fs::read_to_string(target).unwrap(), "{}");
        } else {
            assert_eq!(fs::read_dir(target).unwrap().count(), 0);
        }
    }
}

#[test]
fn prunes_only_immediate_router_mcp_cache_directories_with_lowercase_hex_hashes() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("antigravity-accounts/fixture/home");
    let mcp = profile.join(".gemini/antigravity-cli/mcp");
    let stale = [
        "router-session_01234567",
        "router-coordination_89abcdef",
        "router-workspace_deadbeef",
    ];
    let preserved = [
        "router-session_0123456",
        "router-session_012345678",
        "router-session_ABCDEF01",
        "router-session_abcdefg0",
        "router-session_abcdef01.bak",
        "router-other_abcdef01",
        "agent-router-session_01234567",
        "user-server/router-session_01234567",
    ];
    for path in stale.into_iter().chain(preserved) {
        let nested = mcp.join(path).join("nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("cache.json"), b"fixture").unwrap();
    }
    let plain_file = mcp.join("router-session_ffffffff");
    fs::write(&plain_file, b"plain file").unwrap();

    let pruned = prune_stale_router_mcp_cache_dirs(root.path(), &profile).unwrap();

    assert_eq!(pruned, stale.len());
    for path in stale {
        assert!(!mcp.join(path).exists(), "stale cache survived: {path}");
    }
    for path in preserved {
        assert_eq!(
            fs::read(mcp.join(path).join("nested/cache.json")).unwrap(),
            b"fixture",
            "non-matching cache changed: {path}"
        );
    }
    assert_eq!(fs::read(plain_file).unwrap(), b"plain file");
    assert_eq!(
        prune_stale_router_mcp_cache_dirs(root.path(), &profile).unwrap(),
        0
    );
}

#[test]
fn preserves_profiles_outside_the_router_managed_account_layout() {
    let root = tempfile::tempdir().unwrap();
    let router_root = root.path().join("router");
    fs::create_dir(&router_root).unwrap();
    for relative in [
        "antigravity-accounts/other/home",
        "personal-home",
        "router/custom-profile",
        "router/antigravity-accounts/fixture/custom/home",
    ] {
        let profile = root.path().join(relative);
        let cache = profile.join(".gemini/antigravity-cli/mcp/router-session_01234567");
        fs::create_dir_all(&cache).unwrap();

        let pruned = prune_stale_router_mcp_cache_dirs(&router_root, &profile).unwrap();

        assert_eq!(pruned, 0, "removed a cache in {relative}");
        assert!(cache.is_dir(), "changed a profile in {relative}");
    }
}

#[test]
fn pruning_treats_missing_or_non_directory_cache_paths_as_no_work() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("antigravity-accounts/fixture/home");
    let app_data = profile.join(".gemini/antigravity-cli");
    fs::create_dir_all(&app_data).unwrap();

    assert_eq!(
        prune_stale_router_mcp_cache_dirs(root.path(), &profile).unwrap(),
        0
    );

    let mcp = app_data.join("mcp");
    fs::write(&mcp, b"plain file").unwrap();

    assert_eq!(
        prune_stale_router_mcp_cache_dirs(root.path(), &profile).unwrap(),
        0
    );
    assert_eq!(fs::read(mcp).unwrap(), b"plain file");
}

#[cfg(unix)]
#[test]
fn pruning_accepts_the_macos_var_folders_layout_above_the_router_root() {
    use std::os::unix::fs::symlink;

    let scratch = tempfile::tempdir().unwrap();
    let private_var = scratch.path().join("private/var");
    let canonical_root = private_var.join("folders/fixture/router");
    let profile = canonical_root.join("antigravity-accounts/fixture/home");
    let stale = profile.join(".gemini/antigravity-cli/mcp/router-session_01234567");
    fs::create_dir_all(&stale).unwrap();
    symlink(private_var, scratch.path().join("var")).unwrap();
    let linked_root = scratch.path().join("var/folders/fixture/router");

    let pruned =
        prune_stale_router_mcp_cache_dirs(&linked_root, &profile.canonicalize().unwrap()).unwrap();

    assert_eq!(pruned, 1);
    assert!(!stale.exists());
}

#[cfg(unix)]
#[test]
fn pruning_refuses_symlinked_ancestors_of_the_mcp_cache() {
    use std::os::unix::fs::symlink;

    let profile_path = Path::new("router/antigravity-accounts/fixture/home");
    let cache_path = profile_path.join(".gemini/antigravity-cli/mcp/router-session_01234567");
    for link in cache_path
        .parent()
        .unwrap()
        .ancestors()
        .take_while(|path| !path.as_os_str().is_empty())
    {
        let root = tempfile::tempdir().unwrap();
        let linked_directory = root.path().join(link);
        let target = root.path().join("target");
        let target_cache = target.join(cache_path.strip_prefix(link).unwrap());
        fs::create_dir_all(&target_cache).unwrap();
        fs::create_dir_all(linked_directory.parent().unwrap()).unwrap();
        symlink(target, &linked_directory).unwrap();

        let pruned = prune_stale_router_mcp_cache_dirs(
            &root.path().join("router"),
            &root.path().join(profile_path),
        )
        .unwrap();

        assert_eq!(pruned, 0, "followed a symlink at {}", link.display());
        assert!(linked_directory.is_symlink());
        assert!(target_cache.is_dir());
    }
}

#[cfg(unix)]
#[test]
fn pruning_preserves_matching_symlink_entries_and_continues_to_real_siblings() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("antigravity-accounts/fixture/home");
    let mcp = profile.join(".gemini/antigravity-cli/mcp");
    let target = root.path().join("outside-cache");
    let link = mcp.join("router-session_01234567");
    let stale = mcp.join("router-session_89abcdef");
    fs::create_dir_all(&stale).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep"), b"fixture").unwrap();
    symlink(&target, &link).unwrap();

    let pruned = prune_stale_router_mcp_cache_dirs(root.path(), &profile).unwrap();

    assert_eq!(pruned, 1);
    assert!(!stale.exists());
    assert_eq!(fs::read_link(&link).unwrap(), target);
    assert_eq!(fs::read(target.join("keep")).unwrap(), b"fixture");
}

#[test]
fn only_the_logs_of_earlier_session_processes_are_removed() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("antigravity-accounts/first/home");
    fs::create_dir_all(&profile).unwrap();
    let kept = [
        "acp.log",
        "acp.log.",
        "acp.log.old",
        "acp.log.12a",
        "other.log.12",
    ];
    for name in ["acp.log.13301", "acp.log.7"].into_iter().chain(kept) {
        fs::write(profile.join(name), b"log").unwrap();
    }
    fs::create_dir(profile.join("acp.log.99")).unwrap();

    let pruned = prune_session_process_logs(root.path(), &profile).unwrap();

    assert_eq!(pruned, 2);
    let mut left: Vec<_> = fs::read_dir(&profile)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    let mut expected: Vec<_> = kept.map(str::to_owned).into();
    expected.push("acp.log.99".to_owned());
    expected.sort();
    assert_eq!(left, expected);
}

#[test]
fn the_logs_of_a_folder_that_is_no_account_of_the_router_are_left_alone() {
    let root = tempfile::tempdir().unwrap();
    let elsewhere = root.path().join("elsewhere/home");
    fs::create_dir_all(&elsewhere).unwrap();
    let log = elsewhere.join("acp.log.13301");
    fs::write(&log, b"log").unwrap();

    assert_eq!(
        prune_session_process_logs(root.path(), &elsewhere).unwrap(),
        0
    );
    assert!(log.exists());
}
