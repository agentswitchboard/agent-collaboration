use super::{fixture_root, profile};
use codex_account_adapter::CodexHomeManager;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::Path,
};
use toml::Table;

fn snapshot(path: &Path) -> (u64, Vec<u8>) {
    (
        fs::symlink_metadata(path).unwrap().ino(),
        fs::read(path).unwrap(),
    )
}

#[test]
fn refresh_copies_hooks_and_rules_links_tools_and_preserves_the_running_profile() {
    let (_guard, root) = fixture_root();
    let user = std::path::absolute(root.join("user/.codex")).unwrap();
    let homes = CodexHomeManager::new(root.join("state"), user.clone());
    let account = profile(1);
    let profile_dir = homes.prepare_profile_home(&account).unwrap().root_dir;
    let links = [
        "plugins/cache/acme",
        ".tmp/bundled-marketplaces/openai-bundled",
        "prompts",
        "themes",
    ];
    for path in links {
        fs::create_dir_all(user.join(path)).unwrap();
    }
    fs::write(user.join("config.toml"), "[marketplaces.acme]").unwrap();
    fs::write(user.join("AGENTS.md"), "first").unwrap();
    fs::create_dir_all(profile_dir.join("plugins/cache")).unwrap();
    symlink("dangling", profile_dir.join("themes")).unwrap();
    fs::create_dir(user.join("rules")).unwrap();
    fs::write(user.join("rules/default.rules"), "allow").unwrap();
    fs::write(user.join("rules/readme.md"), "skip").unwrap();
    fs::create_dir_all(profile_dir.join("rules")).unwrap();
    fs::write(profile_dir.join("rules/manual.rules"), "manual").unwrap();
    fs::write(user.join("hooks.json"), r#"{"hooks":{}}"#).unwrap();
    let protected = [
        "auth.json",
        "auth.lock",
        "state_5.sqlite",
        "logs_1.sqlite",
        "models_cache.json",
        "sessions/a",
        "archived_sessions/b",
        "sqlite/db",
        "future/runtime",
        "rules/manual.rules",
    ];
    let snapshots = protected.map(|name| {
        let path = profile_dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, name).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        snapshot(&path)
    });
    let lock = snapshot(&profile_dir.join("profile.lock"));
    homes.sync_profile(&account).unwrap();
    for path in links.into_iter().chain(["AGENTS.md"]) {
        assert_eq!(
            fs::read_link(profile_dir.join(path)).unwrap(),
            user.join(path)
        );
    }
    fs::write(user.join("AGENTS.md"), "second").unwrap();
    assert_eq!(fs::read(profile_dir.join("AGENTS.md")).unwrap(), b"second");
    let rule = profile_dir.join("rules/_switchboard-global-default.rules");
    let hooks = profile_dir.join("hooks.json");
    assert_eq!(fs::read(&rule).unwrap(), b"allow");
    assert!(
        !profile_dir
            .join("rules/_switchboard-global-readme.md")
            .exists()
    );
    assert_eq!(fs::read(&hooks).unwrap(), br#"{"hooks":{}}"#);
    for path in [&rule, &hooks] {
        assert!(path.symlink_metadata().unwrap().is_file());
    }
    let managed = [&rule, &hooks, &profile_dir.join("config.toml")];
    let before = managed.map(|path| snapshot(path));
    homes.prepare_profile_home(&account).unwrap();
    assert_eq!(managed.map(|path| snapshot(path)), before);
    fs::write(user.join("rules/default.rules"), "refreshed").unwrap();
    fs::write(user.join("hooks.json"), "{}").unwrap();
    homes.sync_profile(&account).unwrap();
    assert_eq!(fs::read(&rule).unwrap(), b"refreshed");
    assert_eq!(fs::read(&hooks).unwrap(), b"{}");
    assert_eq!(
        protected.map(|name| snapshot(&profile_dir.join(name))),
        snapshots
    );
    assert_eq!(snapshot(&profile_dir.join("profile.lock")), lock);
}

#[test]
fn config_rebases_paths_and_hook_keys_preserves_existing_approvals_and_isolates_auth_and_state() {
    let (_guard, root) = fixture_root();
    let user = std::path::absolute(root.join("user/.codex")).unwrap();
    let homes = CodexHomeManager::new(root.join("state"), user.clone());
    let account = profile(1);
    let home = std::path::absolute(homes.prepare_profile_home(&account).unwrap().root_dir).unwrap();
    fs::create_dir_all(user.join(".tmp/marketplaces/acme-local")).unwrap();
    let source = user.join("config.toml");
    let destination = home.join("config.toml");
    fs::write(
        &source,
        format!(
            r#"
model_provider = "router"
openai_base_url = "http://127.0.0.1:19741/v1"
chatgpt_base_url = "https://localhost:8070/"
model_instructions_file = "prompt.md"
sqlite_home = "store"
log_dir = "logs"
cli_auth_credentials_store = "keyring"
[model_providers.router]
base_url = "http://localhost:19741"
[profiles.work]
model_provider = "router"
[agents.review]
config_file = "agents/review.toml"
[[skills.config]]
path = "skills/example"
enabled = true
[[skills.config]]
path = "/absolute/example"
enabled = false
[marketplaces.acme-local]
source_type = "git"
source = "https://example.invalid"
[marketplaces.remote-only]
source_type = "git"
source = "https://example.invalid/uncloned"
[marketplaces.openai-bundled]
source_type = "local"
source = "outdated"
[mcp_servers.dev]
url = "http://localhost:8081/mcp"
[hooks.state."{user}/hooks.json:stop:0:0"]
trusted_hash = "copied"
[hooks.state."{user}/hooks.json:start:0:0"]
trusted_hash = "stale"
"#,
            user = user.display()
        ),
    )
    .unwrap();
    fs::write(
        &destination,
        format!(
            r#"
profile_only = "preserve"
sqlite_home = "/unsafe"
base_url = "http://[::1]:88"
[hooks.state."{home}/hooks.json:start:0:0"]
trusted_hash = "local"
"#,
            home = home.display()
        ),
    )
    .unwrap();
    let original = snapshot(&source);
    homes.sync_profile(&account).unwrap();
    let compiled = snapshot(&destination);
    let config = std::str::from_utf8(&compiled.1)
        .unwrap()
        .parse::<Table>()
        .unwrap();
    for key in [
        "model_provider",
        "model_providers",
        "openai_base_url",
        "chatgpt_base_url",
        "sqlite_home",
        "log_dir",
        "base_url",
    ] {
        assert!(!config.contains_key(key), "{key}");
    }
    assert!(config["profiles"]["work"].get("model_provider").is_none());
    assert_eq!(config["profile_only"].as_str(), Some("preserve"));
    assert_eq!(config["cli_auth_credentials_store"].as_str(), Some("file"));
    assert_eq!(
        config["mcp_servers"]["dev"]["url"].as_str(),
        Some("http://localhost:8081/mcp")
    );
    assert_eq!(
        config["model_instructions_file"].as_str(),
        user.join("prompt.md").to_str()
    );
    assert_eq!(
        config["agents"]["review"]["config_file"].as_str(),
        user.join("agents/review.toml").to_str()
    );
    assert_eq!(
        config["skills"]["config"][0]["path"].as_str(),
        user.join("skills/example").to_str()
    );
    assert_eq!(
        config["skills"]["config"][1]["path"].as_str(),
        Some("/absolute/example")
    );
    let markets = &config["marketplaces"];
    assert_eq!(markets["remote-only"]["source_type"].as_str(), Some("git"));
    assert_eq!(
        markets["remote-only"]["source"].as_str(),
        Some("https://example.invalid/uncloned")
    );
    assert_eq!(markets["acme-local"]["source_type"].as_str(), Some("local"));
    assert_eq!(
        markets["acme-local"]["source"].as_str(),
        user.join(".tmp/marketplaces/acme-local").to_str()
    );
    assert_eq!(
        markets["openai-bundled"]["source"].as_str(),
        home.join(".tmp/bundled-marketplaces/openai-bundled")
            .to_str()
    );
    let state = config["hooks"]["state"].as_table().unwrap();
    assert_eq!(state.len(), 2);
    for (event, hash) in [("stop", "copied"), ("start", "local")] {
        let key = format!("{}/hooks.json:{event}:0:0", home.display());
        assert_eq!(state[key.as_str()]["trusted_hash"].as_str(), Some(hash));
    }
    homes.sync_profile(&account).unwrap();
    assert_eq!(snapshot(&source), original);
    assert_eq!(snapshot(&destination), compiled);
    fs::write(&source, "model = \"new-default\"").unwrap();
    homes.sync_profile(&account).unwrap();
    let refreshed = snapshot(&destination);
    let updated = std::str::from_utf8(&refreshed.1)
        .unwrap()
        .parse::<Table>()
        .unwrap();
    assert_eq!(updated["model"].as_str(), Some("new-default"));
    assert!(!updated.contains_key("mcp_servers"));
    assert_eq!(updated["hooks"]["state"], config["hooks"]["state"]);
    fs::write(&source, "[malformed").unwrap();
    assert!(homes.sync_profile(&account).is_err());
    assert_eq!(snapshot(&destination), refreshed);
}

#[test]
fn profile_outputs_cannot_write_through_a_link_into_user_rules() {
    let (_guard, root) = fixture_root();
    let user = std::path::absolute(root.join("user/.codex")).unwrap();
    let homes = CodexHomeManager::new(root.join("state"), user.clone());
    let account = profile(1);
    let profile_dir = homes.prepare_profile_home(&account).unwrap().root_dir;
    let rules = user.join("rules");
    fs::create_dir_all(&rules).unwrap();
    fs::write(rules.join("default.rules"), "keep").unwrap();
    fs::remove_dir_all(profile_dir.join("rules")).unwrap();
    symlink(&rules, profile_dir.join("rules")).unwrap();
    assert!(homes.sync_profile(&account).is_err());
    assert_eq!(fs::read_dir(&rules).unwrap().count(), 1);
    assert_eq!(fs::read(rules.join("default.rules")).unwrap(), b"keep");
}

#[test]
fn marketplace_links_never_share_account_managed_plugin_caches() {
    let (_guard, root) = fixture_root();
    let user = std::path::absolute(root.join("user")).unwrap();
    let source = user.join("plugins/cache");
    let folders = ["acme", "empty", "openai-curated", "openai-curated-remote"];
    let originals = folders.map(|name| {
        let dir = source.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("plugin"), name).unwrap();
        snapshot(&dir.join("plugin"))
    });
    let homes = CodexHomeManager::new(root.join("state"), user.clone());
    let account = profile(1);
    let cache = homes
        .prepare_profile_home(&account)
        .unwrap()
        .root_dir
        .join("plugins/cache");
    fs::create_dir(cache.join("empty")).unwrap();
    let config = user.join("config.toml");
    fs::write(&config, "[marketplaces.acme]\n[marketplaces.empty]").unwrap();
    homes.sync_profile(&account).unwrap();
    assert!(cache.symlink_metadata().unwrap().is_dir());
    assert!(cache.join("empty").symlink_metadata().unwrap().is_dir());
    assert_eq!(
        fs::read_link(cache.join("acme")).unwrap(),
        source.join("acme")
    );
    for name in ["openai-curated", "openai-curated-remote"] {
        let local = cache.join(name);
        fs::create_dir(&local).unwrap();
        fs::write(local.join("plugin"), "private").unwrap();
        fs::remove_dir_all(local).unwrap();
    }
    fs::write(&config, "").unwrap();
    homes.sync_profile(&account).unwrap();
    assert!(cache.join("acme").symlink_metadata().is_err());
    fs::remove_dir(cache.join("empty")).unwrap();
    for name in [
        "openai-curated",
        "openai-api-curated",
        "../escape",
        "a/b",
        ".",
        "..",
    ] {
        fs::write(&config, format!("[marketplaces.'{name}']")).unwrap();
        assert!(homes.sync_profile(&account).is_err());
    }
    fs::write(&config, "").unwrap();
    fs::remove_dir(&cache).unwrap();
    symlink(&source, &cache).unwrap();
    assert!(homes.sync_profile(&account).is_err());
    assert_eq!(
        folders.map(|name| snapshot(&source.join(name).join("plugin"))),
        originals
    );
}

/// Codex 0.179.0 follows a linked folder, skips hidden ones below a root, and knows a skill by
/// its real path (`ext/skills/src/loader`). So one link gives the account what the default home
/// shows, once each.
#[test]
fn the_persons_codex_skills_are_linked_and_only_read() {
    let (_guard, root) = fixture_root();
    let user = std::path::absolute(root.join("user/.codex")).unwrap();
    let homes = CodexHomeManager::new(root.join("state"), user.clone());
    let account = profile(1);
    let own = homes.prepare_profile_home(&account).unwrap().skills_root();
    let link = own.join("switchboard.default-home");
    assert!(fs::symlink_metadata(&link).is_err());
    assert_eq!(
        homes.profile_skill_read_only_roots(&account).unwrap(),
        [std::path::absolute(&own).unwrap()]
    );

    let skills = user.join("skills");
    let shared = user.parent().unwrap().join(".agents/skills");
    for path in [
        skills.join("mine/SKILL.md"),
        skills.join("both/SKILL.md"),
        skills.join(".system/bundled/SKILL.md"),
        shared.join("both/SKILL.md"),
        own.join(".system/bundled/SKILL.md"),
        own.join("installed-here/SKILL.md"),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, path.to_str().unwrap()).unwrap();
    }
    let before = snapshot(&skills.join("mine/SKILL.md"));
    homes.sync_profile(&account).unwrap();
    let inode = fs::symlink_metadata(&link).unwrap().ino();
    homes.sync_profile(&account).unwrap();
    assert_eq!(fs::symlink_metadata(&link).unwrap().ino(), inode);
    assert_eq!(fs::read_link(&link).unwrap(), skills);
    // The real path is the one of the default home.
    assert_eq!(
        link.join("mine/SKILL.md").canonicalize().unwrap(),
        skills.join("mine/SKILL.md").canonicalize().unwrap()
    );
    assert_eq!(
        homes.profile_skill_read_only_roots(&account).unwrap(),
        [
            std::path::absolute(&own).unwrap(),
            skills.clone(),
            std::path::absolute(&shared).unwrap()
        ]
    );
    assert!(own.join("installed-here/SKILL.md").exists());
    assert_eq!(snapshot(&skills.join("mine/SKILL.md")), before);

    homes.remove_profile_home(&account).unwrap();
    assert_eq!(snapshot(&skills.join("mine/SKILL.md")), before);
    homes.prepare_profile_home(&account).unwrap();
    fs::remove_dir_all(&skills).unwrap();
    homes.sync_profile(&account).unwrap();
    assert!(fs::symlink_metadata(&link).is_err());
}

fn running_router() -> switchboard_harness_baseline::RouterEndpoints {
    use switchboard_harness_baseline::{RouterEndpoints, RouterTools};
    RouterEndpoints::at(([127, 0, 0, 1], 28_000).into(), |tools| match tools {
        RouterTools::Session => "/mcp/session",
        RouterTools::Coordination => "/mcp/coordination",
        RouterTools::Workspace => "/mcp/workspace",
    })
}

/// A chat that a person begins in the terminal on this account has the plain set, under the
/// running Router's address, and never a command under one of our names: Codex refuses a
/// thread that switches off a server with a command.
#[test]
fn a_profile_has_the_plain_set_and_our_rules_and_the_persons_other_servers() {
    let (_guard, root) = fixture_root();
    let user = std::path::absolute(root.join("user/.codex")).unwrap();
    fs::create_dir_all(user.join("rules")).unwrap();
    let personal = r#"
[mcp_servers.agent-router-session]
command = "/usr/bin/true"
[mcp_servers.my-name-for-it]
url = "http://localhost:28000/mcp/session"
[mcp_servers.notes]
command = "notes"
"#;
    fs::write(user.join("config.toml"), personal).unwrap();
    fs::write(user.join("rules/switchboard.rules"), "the chats' own copy").unwrap();
    fs::write(user.join("rules/default.rules"), "mine").unwrap();
    let homes = CodexHomeManager::new(root.join("state"), user.clone());
    let account = profile(1);
    let synced = |homes: &CodexHomeManager| {
        let home = homes.sync_profile(&account).unwrap().home.root_dir;
        let config: Table = fs::read_to_string(home.join("config.toml"))
            .unwrap()
            .parse()
            .unwrap();
        (home, config)
    };
    let (home, config) = synced(&homes.clone().with_router(Some(running_router())));
    let servers = config["mcp_servers"].as_table().unwrap();
    assert_eq!(servers.len(), 4);
    assert_eq!(servers["notes"]["command"].as_str(), Some("notes"));
    for tools in ["session", "coordination", "workspace"] {
        let plain = servers[&format!("agent-router-{tools}")]
            .as_table()
            .unwrap();
        assert_eq!(
            plain["url"].as_str().unwrap(),
            format!("http://127.0.0.1:28000/mcp/{tools}")
        );
        assert_eq!(
            plain["default_tools_approval_mode"].as_str(),
            Some("approve")
        );
        assert!(!plain.contains_key("command"));
    }
    let rules = home.join("rules");
    assert_eq!(
        fs::read_to_string(rules.join("switchboard.rules")).unwrap(),
        switchboard_harness_baseline::codex_rules()
    );
    assert!(!rules.join("_switchboard-global-switchboard.rules").exists());
    assert!(rules.join("_switchboard-global-default.rules").is_file());

    // A sync that does not know the address keeps the set that is there.
    assert_eq!(synced(&homes).1, config_with_the_other_name(&config));
    assert_eq!(
        fs::read_to_string(user.join("config.toml")).unwrap(),
        personal,
        "only read"
    );
}

/// Without the address a server under the person's own name is not known to be the Router.
fn config_with_the_other_name(config: &Table) -> Table {
    let mut config = config.clone();
    let servers = config["mcp_servers"].as_table_mut().unwrap();
    servers.insert(
        "my-name-for-it".into(),
        toml::toml! { url = "http://localhost:28000/mcp/session" }.into(),
    );
    config
}
