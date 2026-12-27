//! Compile from a synthetic user home and a real local workspace store.
use super::*;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{MetadataExt, symlink},
};
use switchboard_account_contracts::{
    DoorEpoch, HarnessAccountAdapter, LaunchMode, MAX_SKILL_BUNDLE_BYTES, ProjectionState,
    WorkspaceSkillBundle, WorkspaceSkillFile, WorkspaceSkillSpec, canonical_skill_bundle_bytes,
};
use switchboard_workspace_extensions::skill_projection::{
    sync_workspace_bundle, workspace_skill_bundle_digest,
};
use workspace_ids::WorkspaceId;

fn save(path: &Path, value: Value) {
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}

fn load(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn identity(path: &Path) -> (u64, Vec<u8>) {
    (fs::metadata(path).unwrap().ino(), fs::read(path).unwrap())
}

#[tokio::test]
async fn launch_seeds_personal_links_and_sync_refreshes_user_config_without_touching_runtime() {
    let fixture = Fixture::new();
    let profile = oauth_profile(1, 1);
    let homes = fixture.homes();
    let paths = homes.home_paths(&profile).unwrap();
    let adapter = fixture.adapter(fixture.custody(), &manual_clock(), vec![]);
    let user = &fixture.default_gemini;
    let config = paths.gemini_dir.join("config");
    let shared = fixture.base.join("shared");
    fs::create_dir_all(fixture.base.join(".agents")).unwrap();
    fs::create_dir_all(shared.join("deploy")).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o775)).unwrap();
    symlink(&shared, fixture.base.join(".agents/skills")).unwrap();
    fs::write(shared.join("deploy/SKILL.md"), "personal").unwrap();
    for dir in ["config/plugins", "config/skills", "antigravity-cli"] {
        fs::create_dir_all(user.join(dir)).unwrap();
    }
    fs::write(user.join("GEMINI.md"), "user instructions").unwrap();
    let hooks = json!({"hooks":{"onStart":["one"]}});
    let mcp = json!({"mcpServers":{"alpha":{"command":"one"},"removed":{"command":"old"}}});
    let settings = json!({"model":"m1","theme":"dark","permissions":{"allow":["shell"],"deny":["read_file(/a)"]}});
    save(&user.join("config/hooks.json"), hooks.clone());
    save(&user.join("config/mcp_config.json"), mcp.clone());
    save(&user.join("antigravity-cli/settings.json"), settings);

    // Seed the same empty directories and broken links that a CLI may leave.
    drop(homes.acquire_lock(&profile).unwrap());
    fs::create_dir_all(config.join("plugins")).unwrap();
    symlink(fixture.base.join("missing"), config.join("skills")).unwrap();
    assert!(!config.join(".migrated").exists());
    let spec = adapter
        .launch_spec(
            &profile,
            &person(1),
            DoorEpoch::initial().next().unwrap(),
            LaunchMode::Create,
        )
        .await
        .unwrap();
    assert_eq!(spec.read_only_skill_roots, paths.skill_roots);
    assert!(config.join(".migrated").is_file());
    for entry in ["config/plugins", "config/skills", "GEMINI.md"] {
        assert_eq!(
            fs::read_link(paths.gemini_dir.join(entry)).unwrap(),
            user.join(entry)
        );
    }
    let personal = paths.app_data_dir.join("skills/deploy");
    assert!(personal.is_symlink());
    assert_eq!(fs::read(personal.join("SKILL.md")).unwrap(), b"personal");
    fs::write(shared.join("deploy/SKILL.md"), "live").unwrap();
    assert_eq!(fs::read(personal.join("SKILL.md")).unwrap(), b"live");

    let local_hooks = config.join("hooks.json");
    let local_mcp = config.join("mcp_config.json");
    let local_settings = paths.app_data_dir.join("settings.json");
    assert_eq!(load(&local_hooks), hooks);
    assert_eq!(load(&local_mcp), mcp);
    assert_eq!(
        load(&local_settings),
        with_our_commands(
            json!({"model":"m1","theme":"dark","permissions":{"allow":["shell","read_url(*)"],"deny":["read_file(/a)"]}})
        )
    );
    let updated_hooks = json!({"hooks":{"onStart":["one","two"],"new":["added"]}});
    let updated_mcp = json!({"mcpServers":{"alpha":{"command":"one","args":["a"]},"beta":{}}});
    let updated_settings = json!({"model":"m2","theme":"light","permissions":{
        "allow":["shell"],"deny":["read_file(/a)","read_file(/added-deny)"]
    }});
    save(&user.join("config/hooks.json"), updated_hooks.clone());
    save(&user.join("config/mcp_config.json"), updated_mcp.clone());
    save(
        &user.join("antigravity-cli/settings.json"),
        updated_settings,
    );
    let sources = [
        "config/hooks.json",
        "config/mcp_config.json",
        "antigravity-cli/settings.json",
    ]
    .map(|name| user.join(name));
    let user_before = sources.each_ref().map(|path| identity(path));

    let protected = [
        paths.app_data_dir.join("antigravity-oauth-token"),
        config.join("config.json"),
        paths.app_data_dir.join("projects/session.json"),
        paths.app_data_dir.join("acp.log"),
        paths.gemini_dir.join("unlisted.db"),
    ];
    for file in &protected {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "preserve me").unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::rename(shared.join("deploy"), shared.join("renamed")).unwrap();
    let manual_link = paths.app_data_dir.join("skills/manual");
    symlink(fixture.base.join("missing"), &manual_link).unwrap();
    let before = protected.each_ref().map(|path| identity(path));
    let lock = paths.home.join("profile.lock");
    let lock_before = identity(&lock);
    homes.sync_profile(&profile).unwrap();
    assert!(!personal.is_symlink());
    assert!(manual_link.is_symlink());
    assert!(paths.app_data_dir.join("skills/renamed").is_symlink());
    assert_eq!(load(&local_hooks), updated_hooks);
    assert_eq!(load(&local_mcp), updated_mcp);
    assert_eq!(
        load(&local_settings),
        with_our_commands(json!({"model":"m2","theme":"light","permissions":{
            "allow":["shell","read_url(*)"],"deny":["read_file(/a)","read_file(/added-deny)"]
        }}))
    );
    let configs = [
        local_hooks,
        local_mcp,
        local_settings,
        config.join(".migrated"),
    ];
    let snapshot = configs.each_ref().map(|path| identity(path));
    homes.sync_profile(&profile).unwrap();
    assert_eq!(snapshot, configs.each_ref().map(|path| identity(path)));
    assert_eq!(before, protected.each_ref().map(|path| identity(path)));
    assert_eq!(lock_before, identity(&lock));
    assert_eq!(sources.each_ref().map(|path| identity(path)), user_before);
    assert!(!user.join("config/.migrated").exists());
}

#[test]
fn resync_clears_deleted_hook_and_mcp_files_but_keeps_denies_without_source_settings() {
    let fixture = Fixture::new();
    let profile = oauth_profile(1, 1);
    let homes = fixture.homes();
    let user = &fixture.default_gemini;
    fs::create_dir_all(user.join("config")).unwrap();
    fs::create_dir_all(user.join("antigravity-cli")).unwrap();
    save(
        &user.join("config/hooks.json"),
        json!({"hooks":{"onStart":["one"]}}),
    );
    save(
        &user.join("config/mcp_config.json"),
        json!({"mcpServers":{"old":{}}}),
    );
    save(
        &user.join("antigravity-cli/settings.json"),
        json!({"permissions":{"deny":["read_file(/a)"]}}),
    );
    let home = homes.sync_profile(&profile).unwrap().home;
    let config = home.gemini_dir.join("config");
    let settings = home.app_data_dir.join("settings.json");
    let before = identity(&settings);
    for file in ["hooks.json", "mcp_config.json"] {
        assert!(config.join(file).is_file());
        fs::remove_file(user.join("config").join(file)).unwrap();
    }
    fs::remove_file(user.join("antigravity-cli/settings.json")).unwrap();

    homes.prepare_profile_home(&profile).unwrap();

    assert!(!config.join("hooks.json").exists());
    assert!(!config.join("mcp_config.json").exists());
    assert_eq!(
        load(&settings),
        with_our_commands(
            json!({"permissions":{"allow":["read_url(*)"],"deny":["read_file(/a)"]}})
        )
    );
    assert_eq!(identity(&settings), before);
}

#[test]
fn malformed_user_input_fails_without_overwriting_its_last_good_copy() {
    let fixture = Fixture::new();
    let profile = oauth_profile(1, 1);
    let homes = fixture.homes();
    let home = homes.sync_profile(&profile).unwrap().home;
    for (name, destination) in [
        (
            "config/hooks.json",
            home.gemini_dir.join("config/hooks.json"),
        ),
        (
            "config/mcp_config.json",
            home.gemini_dir.join("config/mcp_config.json"),
        ),
        (
            "antigravity-cli/settings.json",
            home.app_data_dir.join("settings.json"),
        ),
    ] {
        let source = fixture.default_gemini.join(name);
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        save(&source, json!({"fixture":true}));
        homes.sync_profile(&profile).unwrap();
        let good = identity(&destination);
        for bad in ["{broken", "[]"] {
            fs::write(&source, bad).unwrap();
            assert!(homes.sync_profile(&profile).is_err(), "{name}");
            assert_eq!(identity(&destination), good);
        }
        save(&source, json!({"fixture":true}));
    }
}

fn sync_skills(root: &Path, id: &WorkspaceId, revision: u64, names: &[&str]) {
    let skills: Vec<_> = names
        .iter()
        .map(|name| WorkspaceSkillSpec {
            name: (*name).to_owned(),
            relative_files: vec![
                WorkspaceSkillFile {
                    path: "SKILL.md".to_owned(),
                    content: "---\nname: original\ndescription: sample\n---\nname: body\n"
                        .to_owned(),
                },
                WorkspaceSkillFile {
                    path: "scripts/helper.sh".to_owned(),
                    content: "#!/bin/sh\necho helper\n".to_owned(),
                },
            ],
        })
        .collect();
    let bundle = WorkspaceSkillBundle {
        revision,
        expected_digest: workspace_skill_bundle_digest(&skills).unwrap(),
        skills,
    };
    assert_eq!(
        sync_workspace_bundle(root, id, &bundle).unwrap().state,
        ProjectionState::Projected
    );
}

#[test]
fn same_millisecond_workspaces_keep_distinct_names_and_prune_independently() {
    let fixture = Fixture::new();
    let manager = fixture.homes();
    let profile = oauth_profile(1, 1);
    let first: WorkspaceId = "01941f29-7c00-7000-8000-000000000001".parse().unwrap();
    let second: WorkspaceId = "01941f29-7c00-7000-8000-000000000002".parse().unwrap();
    let name = "review-and-deploy-the-current-branch";
    sync_skills(&fixture.root, &first, 1, &[name, "retained"]);
    sync_skills(&fixture.root, &second, 1, &[name]);
    fs::create_dir_all(fixture.base.join(".agents/skills").join(name)).unwrap();
    let home = manager.sync_profile(&profile).unwrap().home;
    let root = home.app_data_dir.join("skills");
    let manual = root.join("switchboard-unrelated");
    fs::create_dir(&manual).unwrap();
    for workspace in [&first, &second] {
        let expected = format!("switchboard-{workspace}-{name}");
        let skill = root.join(&expected);
        let markdown = skill.join("SKILL.md");
        assert_eq!(
            fs::read_to_string(&markdown).unwrap(),
            format!("---\nname: {expected}\ndescription: sample\n---\nname: body\n")
        );
        let script = skill.join("scripts/helper.sh");
        assert_eq!(fs::metadata(markdown).unwrap().mode() & 0o777, 0o644);
        assert_eq!(fs::metadata(script).unwrap().mode() & 0o777, 0o755);
        let source = fixture.root.join(format!(
            "workspace-plugins/{workspace}/skills/{name}/SKILL.md"
        ));
        assert!(
            fs::read_to_string(source)
                .unwrap()
                .starts_with("---\nname: original\n")
        );
    }
    sync_skills(&fixture.root, &first, 2, &["retained"]);
    manager.prepare_profile_home(&profile).unwrap();
    assert!(!root.join(format!("switchboard-{first}-{name}")).exists());
    assert!(
        root.join(format!("switchboard-{first}-retained/SKILL.md"))
            .is_file()
    );
    assert!(
        root.join(format!("switchboard-{second}-{name}/SKILL.md"))
            .is_file()
    );
    assert!(root.join(name).is_symlink());
    assert!(manual.is_dir());
}

#[test]
fn user_input_links_never_become_workspace_or_config_write_targets() {
    let fixture = Fixture::new();
    let manager = fixture.homes();
    for (seed, relative) in [(1, "config"), (2, "app-data/skills")] {
        let profile = oauth_profile(seed, 1);
        drop(manager.acquire_lock(&profile).unwrap());
        let home = manager.home_paths(&profile).unwrap();
        let destination = home.gemini_dir.join(relative);
        let user = fixture.default_gemini.join(relative);
        fs::create_dir_all(&user).unwrap();
        symlink(&user, &destination).unwrap();
        assert!(manager.sync_profile(&profile).is_err());
        assert_eq!(fs::read_dir(&user).unwrap().count(), 0);
    }
}

#[test]
fn adding_the_local_name_does_not_charge_the_wire_budget_twice() {
    let fixture = Fixture::new();
    let manager = fixture.homes();
    let profile = oauth_profile(1, 1);
    let workspace = "01941f29-7c00-7000-8000-000000000001".parse().unwrap();
    let mut skills = vec![WorkspaceSkillSpec {
        name: "limit".to_owned(),
        relative_files: vec![WorkspaceSkillFile {
            path: "SKILL.md".to_owned(),
            content: String::new(),
        }],
    }];
    let overhead = canonical_skill_bundle_bytes(&skills).unwrap().len();
    skills[0].relative_files[0].content = "x".repeat(MAX_SKILL_BUNDLE_BYTES - overhead);
    let source = WorkspaceSkillBundle {
        revision: 1,
        expected_digest: workspace_skill_bundle_digest(&skills).unwrap(),
        skills,
    };
    sync_workspace_bundle(&fixture.root, &workspace, &source).unwrap();
    let home = manager.sync_profile(&profile).unwrap().home;
    let entry = home
        .app_data_dir
        .join(format!("skills/switchboard-{workspace}-limit/SKILL.md"));
    let before = identity(&entry);
    assert_eq!(
        before.1,
        format!(
            "---\nname: switchboard-{workspace}-limit\n---\n{}",
            source.skills[0].relative_files[0].content
        )
        .into_bytes()
    );
    manager.sync_profile(&profile).unwrap();
    assert_eq!(before, identity(&entry));
}

/// `settings` with the rules for our own commands behind its others.
fn with_our_commands(mut settings: Value) -> Value {
    switchboard_harness_baseline::allow_in_antigravity_session(settings.as_object_mut().unwrap())
        .unwrap();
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

/// The Router answers for its own tools in these sessions, so only our commands get rules.
#[test]
fn a_profile_runs_our_commands_unasked_and_holds_no_second_set_of_the_routers_tools() {
    let fixture = Fixture::new();
    let homes = fixture.homes().with_router(Some(running_router()));
    let user = &fixture.default_gemini;
    fs::create_dir_all(user.join("config")).unwrap();
    fs::create_dir_all(user.join("antigravity-cli")).unwrap();
    let servers = json!({"theme": 1, "mcpServers": {
        "agent-router-session": {"serverUrl": "http://127.0.0.1:1/mcp/session"},
        "my-name-for-it": {"serverUrl": "http://localhost:28000/mcp/session"},
        "notes": {"command": "notes"}
    }});
    save(&user.join("config/mcp_config.json"), servers.clone());
    let deny = json!([
        "mcp(agent-router-session/session_rename)",
        "command(agent-sessions)"
    ]);
    save(
        &user.join("antigravity-cli/settings.json"),
        json!({"permissions": {"deny": deny}}),
    );
    let home = homes.sync_profile(&oauth_profile(1, 1)).unwrap().home;
    assert_eq!(
        load(&home.gemini_dir.join("config/mcp_config.json")),
        json!({"theme": 1, "mcpServers": {"notes": {"command": "notes"}}})
    );
    let compiled = load(&home.app_data_dir.join("settings.json"));
    assert_eq!(compiled["permissions"]["deny"], deny);
    let allow = compiled["permissions"]["allow"].as_array().unwrap();
    assert!(allow.contains(&json!("command(codex-router session admit)")));
    assert!(
        !allow
            .iter()
            .any(|rule| rule.as_str().unwrap().starts_with("mcp("))
    );
    assert_eq!(
        load(&user.join("config/mcp_config.json")),
        servers,
        "only read"
    );
}
