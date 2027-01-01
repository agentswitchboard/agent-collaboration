use super::*;

/// Oracle: D84 — the Router's tools reach an agent without HTTP MCP over
/// stdio, through the Host's own executable's bridge subcommand.
#[test]
fn launched_agents_carry_the_hosts_own_stdio_bridge() {
    let root = tempfile::tempdir().expect("router root");
    let startups = configured_provider_startups(root.path(), &[]).expect("defaults");

    let bridged =
        with_router_mcp_stdio_bridge(startups, Some(PathBuf::from("/opt/bin/codex-router")));

    for startup in bridged {
        let ExternalProviderStartup::Launch(binding) = startup else {
            panic!("defaults launch")
        };
        assert_eq!(
            binding.mcp_stdio_bridge,
            Some(codex_router_host::McpStdioBridge {
                executable: PathBuf::from("/opt/bin/codex-router"),
                arguments: vec!["mcp-stdio-bridge".to_owned()],
            })
        );
    }
}

/// Oracle: D1 R19 — a launch that switches every permission check off is
/// refused: from settings, Antigravity is published unavailable saying why;
/// from the flag, the start is refused.
#[test]
fn antigravity_full_access_flag_is_refused_from_settings_and_flags() {
    for flag in [
        "--dangerously-skip-permissions",
        "--dangerously-skip-permissions=true",
        "-dangerously-skip-permissions",
        "-dangerously-skip-permissions=true",
        "-dangerously-skip-permissions=1",
    ] {
        let root = tempfile::tempdir().expect("router root");
        let bytes = format!(
            r#"{{"providers": {{"version":1,"providers":{{"claude":{{"enabled":true,"executable":null,"arguments":[]}},"cursor":{{"enabled":true,"executable":null,"arguments":["acp"]}},"antigravity":{{"enabled":true,"executable":null,"arguments":["acp","{flag}"]}}}}}}}}"#
        );
        std::fs::write(root.path().join("settings.jsonc"), bytes).expect("settings");

        let startups = configured_provider_startups(root.path(), &[]).expect("other agents start");
        let flagged = ExternalProviderLaunchBinding::antigravity(
            PathBuf::from("/opt/agy"),
            vec!["acp".to_owned(), flag.to_owned()],
        );

        let [
            _,
            _,
            ExternalProviderStartup::Unavailable {
                provider: ProviderKind::Antigravity,
                reason,
                ..
            },
        ] = startups.as_slice()
        else {
            panic!("Antigravity must be unavailable: {startups:?}")
        };
        assert!(
            String::from(reason.clone()).contains("D1 R19"),
            "{reason:?}"
        );
        assert_eq!(flagged, Err(codex_router_host::FULL_ACCESS_LAUNCH_REFUSAL));
    }
}

#[test]
fn default_file_selects_both_providers_without_flags() {
    let root = tempfile::tempdir().expect("router root");

    let startups = configured_provider_startups(root.path(), &[]).expect("defaults");

    assert_eq!(startups.len(), 2);
    let ExternalProviderStartup::Launch(claude) = &startups[0] else {
        panic!("Claude should launch")
    };
    assert_eq!(claude.launch.executable, PathBuf::from("node"));
    assert!(claude.launch.arguments.is_empty());
    assert!(claude.launch.environment.is_empty());
    let ExternalProviderStartup::Launch(cursor) = &startups[1] else {
        panic!("Cursor should launch")
    };
    assert_eq!(cursor.launch.executable, PathBuf::from("agent"));
    assert_eq!(cursor.launch.arguments, vec!["acp"]);
    assert!(root.path().join("settings.jsonc").exists());
}

#[test]
fn flag_overrides_disabled_entry_for_one_start_only() {
    let root = tempfile::tempdir().expect("router root");
    let path = root.path().join("settings.jsonc");
    let bytes = br#"{
  // owner-edited providers
  "providers": {"version":1,"providers":{"claude":{"enabled":false,"executable":null,"arguments":[]},"cursor":{"enabled":true,"executable":"/configured/agent","arguments":["acp"]}}},
}"#;
    std::fs::write(&path, bytes).expect("configuration");
    let explicit = claude_sdk_launch(Path::new("/override/sdk.mjs")).expect("explicit launch");

    let startups = configured_provider_startups(root.path(), &[explicit]).expect("merged");

    let ExternalProviderStartup::Launch(claude) = &startups[0] else {
        panic!("explicit Claude should launch")
    };
    assert_eq!(claude.launch.executable, Path::new("node"));
    assert_eq!(
        claude.launch.environment,
        [(SDK_PATH_ENV.into(), "/override/sdk.mjs".into())]
    );
    assert!(claude.launch.arguments.is_empty());
    let ExternalProviderStartup::Launch(cursor) = &startups[1] else {
        panic!("configured Cursor should launch")
    };
    assert_eq!(cursor.launch.executable, PathBuf::from("/configured/agent"));
    assert_eq!(std::fs::read(&path).expect("unchanged file"), bytes);
}

#[test]
fn malformed_file_marks_both_unavailable_without_replacement() {
    let root = tempfile::tempdir().expect("router root");
    let path = root.path().join("settings.jsonc");
    let bytes = b"{not-json";
    std::fs::write(&path, bytes).expect("malformed file");

    let startups = configured_provider_startups(root.path(), &[]).expect("isolated failure");

    for startup in startups {
        let ExternalProviderStartup::Unavailable { reason, fix, .. } = startup else {
            panic!("malformed file cannot launch a provider")
        };
        assert!(String::from(reason).contains(&path.display().to_string()));
        assert!(String::from(fix).contains("correct"));
    }
    assert_eq!(std::fs::read(&path).expect("preserved file"), bytes);
}

#[test]
fn broken_providers_section_marks_both_unavailable_naming_the_section() {
    let root = tempfile::tempdir().expect("router root");
    let path = root.path().join("settings.jsonc");
    let bytes = br#"{"providers": {"version": 9}, "ports": {"router": 28741}}"#;
    std::fs::write(&path, bytes).expect("settings");

    let startups = configured_provider_startups(root.path(), &[]).expect("isolated failure");

    assert_eq!(startups.len(), 2);
    for startup in startups {
        let ExternalProviderStartup::Unavailable { reason, .. } = startup else {
            panic!("a broken providers section cannot launch a provider")
        };
        let reason = String::from(reason);
        assert!(reason.contains(&path.display().to_string()), "{reason}");
        assert!(reason.contains("\"providers\""), "{reason}");
    }
    assert_eq!(std::fs::read(&path).expect("preserved file"), bytes);
}

#[test]
fn duplicate_member_inside_providers_marks_both_unavailable_naming_the_section() {
    let root = tempfile::tempdir().expect("router root");
    let path = root.path().join("settings.jsonc");
    let bytes = br#"{"providers": {"version":1,"version":1,"providers":{"claude":{"enabled":true,"executable":null,"arguments":[]},"cursor":{"enabled":true,"executable":null,"arguments":["acp"]}}}, "ports": {"router": 28741}}"#;
    std::fs::write(&path, bytes).expect("settings");

    let startups = configured_provider_startups(root.path(), &[]).expect("isolated failure");

    for startup in startups {
        let ExternalProviderStartup::Unavailable { reason, .. } = startup else {
            panic!("a repeated member in providers cannot launch a provider")
        };
        let reason = String::from(reason);
        assert!(reason.contains("\"providers\" section"), "{reason}");
        assert!(reason.contains("appears more than once"), "{reason}");
    }
}

#[test]
fn broken_ports_section_keeps_configured_providers_launchable() {
    let root = tempfile::tempdir().expect("router root");
    let bytes = br#"{"ports": {"router": "not-a-port"}, "providers": {"version":1,"providers":{"claude":{"enabled":true,"sdkPath":"/configured/sdk.mjs","arguments":[]},"cursor":{"enabled":true,"executable":null,"arguments":["acp"]}}}}"#;
    std::fs::write(root.path().join("settings.jsonc"), bytes).expect("settings");

    let startups = configured_provider_startups(root.path(), &[]).expect("providers");

    let ExternalProviderStartup::Launch(claude) = &startups[0] else {
        panic!("Claude should launch from its own valid section")
    };
    assert_eq!(claude.launch.executable, Path::new("node"));
    assert_eq!(
        claude.launch.environment,
        [(SDK_PATH_ENV.into(), "/configured/sdk.mjs".into())]
    );
}

#[test]
fn claude_startup_carries_the_cache_warm_setting_and_cursor_carries_none() {
    let root = tempfile::tempdir().expect("router root");
    let bytes = br#"{"providers": {"version":1,"providers":{"claude":{"enabled":true,"executable":null,"arguments":[],"cacheWarm":{"enabled":true,"everyMinutes":30,"forHours":2}},"cursor":{"enabled":true,"executable":null,"arguments":["acp"]}}}}"#;
    std::fs::write(root.path().join("settings.jsonc"), bytes).expect("settings");

    let startups = configured_provider_startups(root.path(), &[]).expect("providers");

    let ExternalProviderStartup::Launch(claude) = &startups[0] else {
        panic!("Claude should launch")
    };
    assert_eq!(
        claude.cache_warm,
        Some(codex_router_host::CacheWarmSetting {
            enabled: true,
            every_minutes: 30,
            for_hours: 2,
        })
    );
    let ExternalProviderStartup::Launch(cursor) = &startups[1] else {
        panic!("Cursor should launch")
    };
    assert_eq!(cursor.cache_warm, None);
}

/// Oracle: DEL-12 Slice 1, Antigravity is opt-in: no entry and no flag
/// starts no Antigravity endpoint at all.
#[test]
fn antigravity_starts_only_when_opted_in() {
    let root = tempfile::tempdir().expect("router root");

    let startups = configured_provider_startups(root.path(), &[]).expect("defaults");

    assert!(startups.iter().all(|startup| !matches!(
        startup,
        ExternalProviderStartup::Launch(binding) if binding.provider() == ProviderKind::Antigravity
    )));
    assert_eq!(startups.len(), 2);
}

#[test]
fn an_antigravity_entry_without_executable_starts_agy_acp_under_its_endpoint() {
    let root = tempfile::tempdir().expect("router root");
    let bytes = br#"{"providers": {"version":1,"providers":{"claude":{"enabled":true,"executable":null,"arguments":[]},"cursor":{"enabled":true,"executable":null,"arguments":["acp"]},"antigravity":{"enabled":true,"executable":null,"arguments":["acp"]}}}}"#;
    std::fs::write(root.path().join("settings.jsonc"), bytes).expect("settings");

    let startups = configured_provider_startups(root.path(), &[]).expect("providers");

    let [_, _, ExternalProviderStartup::Launch(antigravity)] = startups.as_slice() else {
        panic!("Antigravity should launch third: {startups:?}")
    };
    assert_eq!(antigravity.provider(), ProviderKind::Antigravity);
    assert_eq!(
        String::from(antigravity.endpoint_id.clone()),
        "antigravity-local"
    );
    assert_eq!(antigravity.launch.executable, PathBuf::from("agy"));
    assert_eq!(antigravity.launch.arguments, vec!["acp"]);
    assert_eq!(
        antigravity.cache_warm,
        Some(codex_router_host::CacheWarmSetting {
            enabled: true,
            every_minutes: 25,
            for_hours: 3,
        }),
        "Antigravity without a setting carries its 25m / 3h default"
    );
}

#[test]
fn cursor_and_antigravity_startups_carry_their_configured_cache_warm() {
    let root = tempfile::tempdir().expect("router root");
    let bytes = br#"{"providers": {"version":1,"providers":{"claude":{"enabled":true,"executable":null,"arguments":[]},"cursor":{"enabled":true,"executable":null,"arguments":["acp"],"cacheWarm":{"enabled":true,"everyMinutes":20,"forHours":2}},"antigravity":{"enabled":true,"executable":null,"arguments":["acp"],"cacheWarm":{"enabled":false,"everyMinutes":10,"forHours":1}}}}}"#;
    std::fs::write(root.path().join("settings.jsonc"), bytes).expect("settings");

    let startups = configured_provider_startups(root.path(), &[]).expect("providers");

    let [
        _,
        ExternalProviderStartup::Launch(cursor),
        ExternalProviderStartup::Launch(antigravity),
    ] = startups.as_slice()
    else {
        panic!("Cursor and Antigravity should launch: {startups:?}")
    };
    assert_eq!(
        cursor.cache_warm,
        Some(codex_router_host::CacheWarmSetting {
            enabled: true,
            every_minutes: 20,
            for_hours: 2,
        })
    );
    assert_eq!(
        antigravity.cache_warm,
        Some(codex_router_host::CacheWarmSetting {
            enabled: false,
            every_minutes: 10,
            for_hours: 1,
        })
    );
}

#[test]
fn a_disabled_antigravity_entry_is_published_unavailable() {
    let root = tempfile::tempdir().expect("router root");
    let bytes = br#"{"providers": {"version":1,"providers":{"claude":{"enabled":true,"executable":null,"arguments":[]},"cursor":{"enabled":true,"executable":null,"arguments":["acp"]},"antigravity":{"enabled":false,"executable":null,"arguments":["acp"]}}}}"#;
    std::fs::write(root.path().join("settings.jsonc"), bytes).expect("settings");

    let startups = configured_provider_startups(root.path(), &[]).expect("providers");

    assert!(
        matches!(
            startups.as_slice(),
            [
                _,
                _,
                ExternalProviderStartup::Unavailable {
                    provider: ProviderKind::Antigravity,
                    ..
                }
            ]
        ),
        "{startups:?}"
    );
}

#[test]
fn the_antigravity_flag_starts_it_without_an_entry_and_overrides_the_entry() {
    let root = tempfile::tempdir().expect("router root");
    let explicit = ExternalProviderLaunchBinding::antigravity(
        PathBuf::from("/override/agy"),
        vec!["acp".to_owned(), "--add-dir".to_owned()],
    )
    .expect("explicit launch");

    let startups = configured_provider_startups(root.path(), &[explicit]).expect("flag-only start");

    let [_, _, ExternalProviderStartup::Launch(antigravity)] = startups.as_slice() else {
        panic!("the flag should start Antigravity: {startups:?}")
    };
    assert_eq!(
        antigravity.launch.executable,
        PathBuf::from("/override/agy")
    );
    assert_eq!(antigravity.launch.arguments, vec!["acp", "--add-dir"]);
}

#[test]
fn a_broken_section_marks_antigravity_unavailable_only_when_flagged() {
    let root = tempfile::tempdir().expect("router root");
    std::fs::write(root.path().join("settings.jsonc"), b"{not-json").expect("malformed");
    let explicit =
        ExternalProviderLaunchBinding::antigravity(PathBuf::from("/override/agy"), Vec::new())
            .expect("explicit launch");

    let unflagged = configured_provider_startups(root.path(), &[]).expect("isolated");
    let flagged = configured_provider_startups(root.path(), &[explicit]).expect("isolated flagged");

    assert_eq!(unflagged.len(), 2);
    assert!(
        matches!(
            flagged.as_slice(),
            [
                _,
                _,
                ExternalProviderStartup::Unavailable {
                    provider: ProviderKind::Antigravity,
                    ..
                }
            ]
        ),
        "{flagged:?}"
    );
}

#[test]
fn claude_without_the_setting_carries_the_default_on_55_and_3_and_cursor_stays_off() {
    let root = tempfile::tempdir().expect("router root");

    let startups = configured_provider_startups(root.path(), &[]).expect("defaults");

    let [
        ExternalProviderStartup::Launch(claude),
        ExternalProviderStartup::Launch(cursor),
    ] = startups.as_slice()
    else {
        panic!("Claude and Cursor should launch: {startups:?}")
    };
    assert_eq!(
        claude.cache_warm,
        Some(codex_router_host::CacheWarmSetting {
            enabled: true,
            every_minutes: 55,
            for_hours: 3,
        })
    );
    assert_eq!(cursor.cache_warm, None, "Cursor is off unless configured");
}

#[test]
fn claude_sdk_path_from_settings_yields_to_one_start_flag() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.jsonc");
    let bytes=br#"{"providers":{"version":1,"providers":{"claude":{"enabled":true,"arguments":[],"sdkPath":"/configured/sdk.mjs"},"cursor":{"enabled":true,"arguments":["acp"]}}}}"#;
    std::fs::write(&path, bytes).unwrap();
    let explicit = claude_sdk_launch(Path::new("/explicit/sdk.mjs")).unwrap();
    for (overrides, expected) in [
        (vec![], "/configured/sdk.mjs"),
        (vec![explicit], "/explicit/sdk.mjs"),
    ] {
        let startups = configured_provider_startups(root.path(), &overrides).unwrap();
        let ExternalProviderStartup::Launch(binding) = &startups[0] else {
            panic!("expected a Claude launch")
        };
        assert_eq!(binding.launch.executable, Path::new("node"));
        assert_eq!(
            binding.launch.environment,
            vec![(SDK_PATH_ENV.to_owned(), expected.to_owned())]
        );
        assert!(binding.launch.arguments.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn legacy_claude_acp_defaults_upgrade_to_node_without_rewriting_settings() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.jsonc");
    let homebrew = r#"{"providers":{"version":1,"providers":{"claude":{"enabled":true,"executable":"/opt/homebrew/bin/claude-agent-acp","arguments":[]},"cursor":{"enabled":true,"executable":null,"arguments":["acp"]}}}}"#;
    for settings in [
        homebrew.to_owned(),
        homebrew.replace("/opt/homebrew/bin/", ""),
    ] {
        std::fs::write(&path, &settings).unwrap();

        let startups = configured_provider_startups(root.path(), &[]).unwrap();

        let [
            ExternalProviderStartup::Launch(claude),
            ExternalProviderStartup::Launch(cursor),
        ] = startups.as_slice()
        else {
            panic!("expected both providers to launch: {startups:?}")
        };
        assert_eq!(claude.provider(), ProviderKind::ClaudeCode);
        assert_eq!(claude.launch.executable, Path::new("node"));
        assert!(claude.launch.arguments.is_empty());
        assert!(claude.launch.environment.is_empty());
        assert_eq!(cursor.provider(), ProviderKind::Cursor);
        assert_eq!(cursor.launch.arguments, ["acp"]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), settings);
    }
}

#[test]
fn retired_claude_settings_disable_only_claude_until_sdk_path_is_selected() {
    for (executable, arguments) in [
        (Some("/usr/local/bin/custom-claude-wrapper"), vec![]),
        (Some("claude-agent-acp"), vec!["--stdio"]),
        (
            Some("/opt/homebrew/bin/claude-agent-acp"),
            vec!["--dangerously-skip-permissions"],
        ),
        (None, vec!["--permission-mode", "plan"]),
        (Some("/custom/adapter"), vec!["--inspect"]),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.jsonc");
        let mut settings = serde_json::json!({"providers":{"version":1,"providers":{
            "claude":{"enabled":true,"executable":executable,"arguments":arguments},
            "cursor":{"enabled":true,"arguments":["acp"]}
        }}});
        let original = settings.to_string();
        std::fs::write(&path, &original).unwrap();
        let startups = configured_provider_startups(root.path(), &[]).unwrap();
        let [
            ExternalProviderStartup::Unavailable {
                provider: ProviderKind::ClaudeCode,
                fix,
                ..
            },
            ExternalProviderStartup::Launch(cursor),
        ] = startups.as_slice()
        else {
            panic!("expected isolated Claude refusal: {startups:?}")
        };
        assert_eq!(cursor.provider(), ProviderKind::Cursor);
        assert_eq!(
            String::from(fix.clone()),
            "claude-agent-acp is retired; remove executable/arguments from providers.claude in settings.jsonc (or set sdkPath) and restart the Host"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        settings["providers"]["providers"]["claude"]["sdkPath"] = "/configured/sdk.mjs".into();
        std::fs::write(&path, settings.to_string()).unwrap();
        let startups = configured_provider_startups(root.path(), &[]).unwrap();
        let ExternalProviderStartup::Launch(binding) = &startups[0] else {
            panic!("expected SDK path override")
        };
        assert_eq!(binding.launch.executable, Path::new("node"));
        assert!(binding.launch.arguments.is_empty());
        assert_eq!(
            binding.launch.environment,
            [(SDK_PATH_ENV.into(), "/configured/sdk.mjs".into())]
        );
    }
}

#[test]
fn retired_account_setting_preserves_configured_launches_and_work_roots() {
    for retired in [None, Some(false), Some(true)] {
        let root = tempfile::tempdir().unwrap();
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
        std::fs::write(
            root.path().join("settings.jsonc"),
            serde_json::json!({"providers":section}).to_string(),
        )
        .unwrap();
        let startups = configured_provider_startups(root.path(), &[]).unwrap();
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
