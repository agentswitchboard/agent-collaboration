//! Filesystem contracts shared by explicit sync and automatic worker preparation.
use super::*;
use claude_account_adapter::ClaudeAdapterError;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{MetadataExt, symlink},
};
use switchboard_account_contracts::{
    DoorEpoch, HarnessAccountAdapter, LaunchMode, WorkspaceSkillBundle, WorkspaceSkillFile,
    WorkspaceSkillSpec,
};
use switchboard_workspace_extensions::skill_projection::{
    sync_workspace_bundle, workspace_skill_bundle_digest,
};
use workspace_ids::WorkspaceId;

fn write_json(path: &Path, value: Value) {
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn identity(path: &Path) -> (u64, Vec<u8>) {
    (
        fs::symlink_metadata(path).unwrap().ino(),
        fs::read(path).unwrap(),
    )
}

#[tokio::test]
async fn explicit_sync_and_worker_launch_refresh_personal_files_without_touching_live_state() {
    let fixture = Fixture::new();
    let homes = fixture.homes();
    let profile = personal(1, 1);
    let home = homes.sync_profile(&profile).unwrap().home;
    let config = &home.config_dir;
    let global = fixture.base.join(".claude.json");
    let local = config.join(".claude.json");
    let user = &fixture.default_home;
    fs::create_dir(user).unwrap();
    let mcp = json!({"tool":{"command":"example","args":["-v"],"env":{"USE_OPTION":"true"}}});
    write_json(
        &global,
        json!({
            "oauthAccount":{"name":"ambient"},"primaryApiKey":"ambient","userID":"ambient",
            "hasCompletedOnboarding":true,"globalCache":{},"accountCacheData":1,
            "mcpServers":mcp,
            "projects":{
                "/existing":{"hasTrustDialogAccepted":true,"lastSession":"ambient"},
                "/new":{"hasTrustDialogAccepted":true,"other":5},
                "/noTrust":{"history":["never-copy"]}
            }
        }),
    );
    write_json(
        &local,
        json!({
            "oauthAccount":{"name":"profile"},"userID":"profile","hasCompletedOnboarding":false,
            "futureField":{"v":1},"projects":{
                "/existing":{"hasTrustDialogAccepted":false,"keep":1},
                "/onlyHere":{"hasTrustDialogAccepted":true}
            }
        }),
    );
    let user_settings = user.join("settings.json");
    let settings = config.join("settings.json");
    let hooks = json!({"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo fixture"}]}]});
    write_json(
        &user_settings,
        json!({
            "enabledPlugins":{"alpha":true},"permissions":{"allow":["Read"]},"hooks":hooks,
            "apiKeyHelper":"never copy",
            "env":{"ANTHROPIC_API_KEY":"ambient","ANTHROPIC_BASE_URL":"http://localhost","ANTHROPIC_CUSTOM":"ambient",
                "KEEP_THIS":"unchanged","ANTHROPIC":"keep","CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC":"1"},
            "unknownSetting":3
        }),
    );
    let protected: Vec<_> = [
        ".credentials.json",
        "sessions/pid",
        "projects/task",
        "history.jsonl",
        "cache/free",
        "todos/item",
        "tasks/record",
        "shell-snapshots/snapshot",
        "unknown/state",
        "skills/only-here/SKILL.md",
    ]
    .into_iter()
    .map(|name| {
        let path = config.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, name.as_bytes()).unwrap();
        if name == ".credentials.json" {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let initial = identity(&path);
        (path, initial)
    })
    .collect();
    let lock = config.parent().unwrap().join("profile.lock");
    let originals = [&global, &user_settings, &lock].map(|path| identity(path));
    let home_again = homes.sync_profile(&profile).unwrap().home;
    assert_eq!(home_again, home);
    assert_eq!(
        read_json(&local),
        json!({
            "oauthAccount":{"name":"profile"},"userID":"profile","hasCompletedOnboarding":false,
            "futureField":{"v":1},"mcpServers":mcp,
            "projects":{
                "/existing":{"hasTrustDialogAccepted":false,"keep":1},
                "/new":{"hasTrustDialogAccepted":true},
                "/onlyHere":{"hasTrustDialogAccepted":true}
            }
        })
    );
    assert_eq!(
        read_json(&settings),
        with_our_rules(json!({
            "enabledPlugins":{"alpha":true},"permissions":{"allow":["Read"]},"hooks":hooks,
            "env":{"ANTHROPIC_CUSTOM":"ambient","KEEP_THIS":"unchanged","ANTHROPIC":"keep","CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC":"1"},
            "unknownSetting":3
        }))
    );
    let stable = [&local, &settings].map(|path| identity(path));
    homes.prepare_profile_home(&profile).unwrap();
    assert_eq!(stable, [&local, &settings].map(|path| identity(path)));
    assert_eq!(
        originals,
        [&global, &user_settings, &lock].map(|path| identity(path))
    );
    let fresh = homes.sync_profile(&personal(2, 1)).unwrap().home;
    assert_eq!(
        read_json(&fresh.config_dir.join(".claude.json")),
        json!({"mcpServers":mcp,
        "projects":{"/new":{"hasTrustDialogAccepted":true},"/existing":{"hasTrustDialogAccepted":true}}})
    );
    write_json(&user_settings, json!({"enabledPlugins":{"beta":true}}));
    let mut edited = read_json(&local);
    edited["mcpServers"]["profile-only"] = json!({"command":"local","args":["keep"]});
    write_json(&local, edited);
    write_json(
        &global,
        json!({"mcpServers":{"tool":{"command":"updated"},"new":{"command":"run"}}}),
    );
    let user_before = identity(&global);
    let adapter = fixture.adapter(fixture.custody(), manual_clock(), vec![]);
    let launch = adapter
        .launch_spec(
            &profile,
            &person(1),
            DoorEpoch::initial().next().unwrap(),
            LaunchMode::Create,
        )
        .await
        .unwrap();
    assert_eq!(launch.config_dir, *config);
    assert_eq!(
        read_json(&settings),
        with_our_rules(json!({"enabledPlugins":{"beta":true}}))
    );
    assert_eq!(
        read_json(&local)["mcpServers"],
        json!({
            "tool":{"command":"updated"},
            "new":{"command":"run"},
            "profile-only":{"command":"local","args":["keep"]}
        })
    );
    assert_eq!(identity(&global), user_before);
    assert_eq!(read_json(&local)["oauthAccount"], json!({"name":"profile"}));
    for (path, before) in protected {
        assert_eq!(identity(&path), before, "{}", path.display());
    }
}

#[test]
fn malformed_mcp_maps_never_overwrite_the_profile() {
    let fixture = Fixture::new();
    let homes = fixture.homes();
    let profile = personal(1, 1);
    let local = homes
        .sync_profile(&profile)
        .unwrap()
        .home
        .config_dir
        .join(".claude.json");
    let global = fixture.base.join(".claude.json");
    for (source, existing) in [
        (json!([]), json!({"local":{}})),
        (json!({"user":{}}), json!([])),
    ] {
        write_json(&global, json!({"mcpServers":source}));
        write_json(&local, json!({"mcpServers":existing,"userID":"private"}));
        let before = identity(&local);
        assert!(homes.sync_profile(&profile).is_err());
        assert_eq!(identity(&local), before);
    }
}

#[test]
fn links_track_personal_files_skip_synced_and_allow_normal_directory_modes() {
    let fixture = Fixture::new();
    let user = &fixture.default_home;
    let homes = fixture.homes();
    let profile = personal(1, 1);
    let home = homes.sync_profile(&profile).unwrap().home;
    let config = &home.config_dir;
    for name in [
        "agents",
        "commands",
        "hooks",
        "skills/synced",
        "skills/alpha",
    ] {
        fs::create_dir_all(user.join(name)).unwrap();
    }
    let original = fixture.base.join("instructions");
    fs::write(&original, b"before").unwrap();
    symlink(&original, user.join("CLAUDE.md")).unwrap();
    symlink(user.join("skills/alpha"), user.join("skills/beta")).unwrap();
    fs::create_dir_all(fixture.base.join(".agents")).unwrap();
    symlink(user.join("skills"), fixture.base.join(".agents/skills")).unwrap();
    for name in ["skills", "plugins"] {
        fs::create_dir_all(config.join(name)).unwrap();
        fs::set_permissions(config.join(name), fs::Permissions::from_mode(0o775)).unwrap();
    }
    let roots = homes.profile_skill_read_only_roots(&profile).unwrap();
    assert!(roots.contains(&fixture.base.join(".agents/skills")));
    for name in [
        "CLAUDE.md",
        "agents",
        "commands",
        "hooks",
        "skills/alpha",
        "skills/beta",
    ] {
        assert_eq!(fs::read_link(config.join(name)).unwrap(), user.join(name));
    }
    assert!(!config.join("skills/synced").is_symlink());
    assert!(!config.join("skills/synced").exists());
    assert!(!config.join("skills").is_symlink());
    assert!(!config.join("plugins").is_symlink());
    fs::write(&original, b"updated").unwrap();
    assert_eq!(fs::read(config.join("CLAUDE.md")).unwrap(), b"updated");
    let before = identity(&config.join("CLAUDE.md"));
    homes.sync_profile(&profile).unwrap();
    assert_eq!(before, identity(&config.join("CLAUDE.md")));
}

#[test]
fn malformed_json_does_not_replace_auth_and_a_busy_profile_does_not_sync() {
    let fixture = Fixture::new();
    let profile = personal(1, 1);
    let homes = fixture.homes();
    let config = homes.sync_profile(&profile).unwrap().home.config_dir;
    let local = config.join(".claude.json");
    let global = fixture.base.join(".claude.json");
    write_json(&global, json!({"mcpServers":{}}));
    fs::write(&local, b"{broken").unwrap();
    let before = identity(&local);
    assert!(homes.sync_profile(&profile).is_err());
    assert_eq!(identity(&local), before);
    write_json(&local, json!({"userID":"local"}));
    let before = identity(&local);
    let guard = homes.acquire_lock(&profile).unwrap();
    assert!(matches!(
        homes.sync_profile(&profile),
        Err(ClaudeAdapterError::DirectoryLockBusy)
    ));
    assert_eq!(identity(&local), before);
    drop(guard);
    homes.sync_profile(&profile).unwrap();
    assert_eq!(read_json(&local), json!({"userID":"local","mcpServers":{}}));
}

#[tokio::test]
async fn workspace_plugins_are_selected_by_full_id_and_never_copied_into_a_profile() {
    let fixture = Fixture::new();
    let homes = fixture.homes();
    let adapter = fixture.adapter(fixture.custody(), manual_clock(), Vec::new());
    let profile = personal(1, 1);
    let ids = [1, 2].map(|seed| {
        String::from(AccountProfileId::new_v7(7, [seed; 10]))
            .parse::<WorkspaceId>()
            .unwrap()
    });
    assert!(homes.workspace_plugin_paths(&ids[0]).unwrap().is_empty());
    for (revision, id) in (1_u64..).zip(&ids) {
        let skills = vec![WorkspaceSkillSpec {
            name: "lookup".into(),
            relative_files: vec![WorkspaceSkillFile {
                path: "SKILL.md".into(),
                content: format!("fixture {revision}"),
            }],
        }];
        let bundle = WorkspaceSkillBundle {
            revision,
            expected_digest: workspace_skill_bundle_digest(&skills).unwrap(),
            skills,
        };
        sync_workspace_bundle(&fixture.root, id, &bundle).unwrap();
    }
    let launch = adapter
        .launch_spec(
            &profile,
            &person(1),
            DoorEpoch::initial().next().unwrap(),
            LaunchMode::Create,
        )
        .await
        .unwrap();
    for (revision, id) in (1_u64..).zip(&ids) {
        let selected = adapter.workspace_plugin_paths(id).unwrap();
        let expected = fixture.root.join("workspace-plugins").join(id.as_str());
        assert_eq!(selected.as_slice(), std::slice::from_ref(&expected));
        assert_eq!(
            fs::read_to_string(expected.join("skills/lookup/SKILL.md")).unwrap(),
            format!("fixture {revision}")
        );
        assert!(
            !launch
                .read_only_skill_roots
                .iter()
                .any(|path| path.starts_with(&expected))
        );
    }
    assert_eq!(
        fs::read_dir(launch.config_dir.join("skills"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test]
async fn decomposed_router_path_uses_one_composed_config_directory() {
    let fixture = Fixture::new();
    let composed = fixture.root.join("café");
    fs::create_dir(&composed).unwrap();
    private(&composed);
    let decomposed = fixture.root.join("cafe\u{301}");
    let homes =
        ClaudeHomeManager::for_router_root(&decomposed, fixture.default_home.clone()).unwrap();
    let custody = fixture.custody();
    let store = custody.store_id();
    let adapter = ClaudeAccountAdapter::new(
        homes,
        NativeClaudeCli::new(
            fixture.fake_claude(),
            manual_clock(),
            Duration::from_secs(10),
            vec![],
        ),
        custody,
        store,
        manual_clock(),
    );
    let profile = personal(1, 1);
    adapter.probe_auth_status(&profile).await.unwrap();
    let spec = adapter
        .launch_spec(
            &profile,
            &person(1),
            DoorEpoch::initial().next().unwrap(),
            LaunchMode::Create,
        )
        .await
        .unwrap();
    let expected = composed
        .join("accounts/claude")
        .join(String::from(profile.profile_id))
        .join("config");
    assert_eq!(spec.config_dir, expected);
    assert_eq!(spec.override_value("CLAUDE_CONFIG_DIR"), expected.to_str());
    assert!(fixture.recorded_env().contains(&(
        "CLAUDE_CONFIG_DIR".into(),
        expected.to_str().unwrap().to_owned()
    )));
}

#[test]
fn linked_settings_are_copied_locally_and_a_non_directory_hook_is_not_linked() {
    let fixture = Fixture::new();
    let homes = fixture.homes();
    let profile = personal(1, 1);
    let config = homes.prepare_profile_home(&profile).unwrap().config_dir;
    let user = &fixture.default_home;
    fs::create_dir(user).unwrap();
    fs::write(user.join("hooks"), "file").unwrap();
    let original = fixture.base.join("settings-source");
    write_json(
        &original,
        json!({"apiKeyHelper":"fixture","env":{"ANTHROPIC_BASE_URL":"example","KEEP":"yes"}}),
    );
    let before = identity(&original);
    symlink(&original, user.join("settings.json")).unwrap();
    fs::remove_file(config.join("settings.json")).unwrap();
    symlink(&original, config.join("settings.json")).unwrap();
    homes.sync_profile(&profile).unwrap();
    assert_eq!(identity(&original), before);
    assert!(!config.join("settings.json").is_symlink());
    assert!(!config.join("hooks").is_symlink());
    let settings = config.join("settings.json");
    assert_eq!(
        read_json(&settings),
        with_our_rules(json!({"env":{"KEEP":"yes"}}))
    );
    let synced = identity(&settings);
    write_json(&original, json!({"env":[true]}));
    assert!(homes.sync_profile(&profile).is_err());
    assert_eq!(identity(&settings), synced);
}

#[test]
fn linked_profile_destinations_never_mutate_the_user_home_or_reuse_its_login() {
    let fixture = Fixture::new();
    let user = &fixture.default_home;
    fs::create_dir_all(user.join("skills/shared")).unwrap();
    fs::create_dir_all(user.join("other")).unwrap();
    let account = fixture.base.join(".claude.json");
    write_json(
        &account,
        json!({"oauthAccount":{"name":"user"},"primaryApiKey":"ambient","mcpServers":{"tool":{"command":"demo"}}}),
    );
    let before = identity(&account);
    let homes = fixture.homes();
    let profile = personal(1, 1);
    let config = homes.home_paths(&profile).unwrap().config_dir;
    {
        let _guard = homes.acquire_lock(&profile).unwrap();
        symlink(user.join("other"), config.join("skills")).unwrap();
        symlink(&account, config.join(".claude.json")).unwrap();
    }
    homes.sync_profile(&profile).unwrap();
    assert_eq!(identity(&account), before);
    assert_eq!(fs::read_dir(user.join("other")).unwrap().count(), 0);
    assert!(!config.join(".claude.json").is_symlink());
    assert_eq!(
        read_json(&config.join(".claude.json")),
        json!({"mcpServers":{"tool":{"command":"demo"}}})
    );
    let other = personal(2, 1);
    let other_config = homes.home_paths(&other).unwrap().config_dir;
    fs::create_dir(other_config.parent().unwrap()).unwrap();
    private(other_config.parent().unwrap());
    symlink(user, &other_config).unwrap();
    assert!(homes.sync_profile(&other).is_err());
    assert!(!user.join("plugins").exists());
    assert!(!user.join(".claude.json").exists());
}

/// `settings` with the rules for the Router's tools and our commands behind its others.
fn with_our_rules(mut settings: Value) -> Value {
    switchboard_harness_baseline::allow_in_claude(settings.as_object_mut().unwrap()).unwrap();
    settings
}

fn running_router() -> switchboard_harness_baseline::RouterEndpoints {
    use switchboard_harness_baseline::{RouterEndpoints, RouterTools};
    RouterEndpoints::at(([127, 0, 0, 1], 28_000).into(), |tools| match tools {
        RouterTools::Session => "/mcp/session",
        RouterTools::Coordination => "/mcp/coordination",
        RouterTools::Workspace => "/mcp/workspace",
    })
}

/// A session gets the Router's own set beside these files, so no second one may be in them,
/// not even from an earlier sync or under a name that the person chose.
#[test]
fn a_profile_uses_the_routers_tools_unasked_and_holds_no_second_set_of_them() {
    let fixture = Fixture::new();
    let homes = fixture.homes().with_router(Some(running_router()));
    let profile = personal(1, 1);
    let config = homes.sync_profile(&profile).unwrap().home.config_dir;
    let (local, settings) = (config.join(".claude.json"), config.join("settings.json"));
    let allowed = |path: &Path| {
        read_json(path)["permissions"]["allow"]
            .as_array()
            .unwrap()
            .clone()
    };
    assert!(
        allowed(&settings).contains(&json!("mcp__router-session__*")),
        "without a file of the person's"
    );

    write_json(
        &local,
        json!({"userID": "profile", "mcpServers": {
            "agent-router-session": {"type": "http", "url": "http://127.0.0.1:1/mcp/session"},
            "only-here": {"command": "x"}
        }}),
    );
    homes.sync_profile(&profile).unwrap();
    assert_eq!(
        read_json(&local)["mcpServers"],
        json!({"only-here": {"command": "x"}})
    );

    fs::create_dir(&fixture.default_home).unwrap();
    let personal_servers = json!({"mcpServers": {
        "agent-router-workspace": {"type": "http", "url": "http://127.0.0.1:28000/mcp/workspace"},
        "my-name-for-it": {"type": "http", "url": "http://localhost:28000/mcp/session"},
        "notes": {"command": "notes"}
    }});
    write_json(&fixture.base.join(".claude.json"), personal_servers.clone());
    let rules = json!({"permissions": {
        "allow": ["Read"], "deny": ["mcp__router-session__session_rename"], "ask": ["Bash(agent-sessions:*)"]
    }});
    write_json(&fixture.default_home.join("settings.json"), rules.clone());
    homes.sync_profile(&profile).unwrap();
    assert_eq!(
        read_json(&local)["mcpServers"],
        json!({"only-here": {"command": "x"}, "notes": {"command": "notes"}})
    );
    let compiled = read_json(&settings);
    assert_eq!(
        compiled["permissions"]["deny"],
        rules["permissions"]["deny"]
    );
    assert_eq!(compiled["permissions"]["ask"], rules["permissions"]["ask"]);
    let allow = allowed(&settings);
    assert_eq!(allow.first(), Some(&json!("Read")));
    for rule in [
        "mcp__router-session__*",
        "mcp__agent-router-session__*",
        "Bash(agent-collaboration:*)",
    ] {
        assert_eq!(
            allow.iter().filter(|found| **found == json!(rule)).count(),
            1,
            "{rule}"
        );
    }
    let before = [identity(&local), identity(&settings)];
    homes.sync_profile(&profile).unwrap();
    assert_eq!(
        [identity(&local), identity(&settings)],
        before,
        "twice is once"
    );
    // The person's own files are only read.
    assert_eq!(
        read_json(&fixture.base.join(".claude.json")),
        personal_servers
    );
    assert_eq!(
        read_json(&fixture.default_home.join("settings.json")),
        rules
    );
}

/// Rules in a form that the Router does not know cost the questions, not the account.
#[test]
fn settings_with_rules_of_an_unknown_form_are_copied_as_they_are() {
    let fixture = Fixture::new();
    fs::create_dir(&fixture.default_home).unwrap();
    let odd = json!({"permissions": ["new form"]});
    write_json(&fixture.default_home.join("settings.json"), odd.clone());
    let config = fixture
        .homes()
        .sync_profile(&personal(1, 1))
        .unwrap()
        .home
        .config_dir;
    assert_eq!(read_json(&config.join("settings.json")), odd);
}
