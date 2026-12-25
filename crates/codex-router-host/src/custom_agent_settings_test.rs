use super::*;
use serde_json::json;

#[test]
fn settings_isolate_invalid_agents_and_redact_values() {
    let root = tempfile::tempdir().unwrap();
    let mut section = serde_json::to_value(crate::ProviderConfigurationEntries::default()).unwrap();
    let valid = json!({"name":"Example","enabled":true,"executable":"/opt/test/agent","arguments":["acp"],"environment":{"TEST":"private-canary"},"safeModes":["plan"]});
    let mut custom = json!({"demo":valid,"Bad":valid});
    for (key, field, value) in [
        ("invalid", "name", json!("Claude Code")),
        ("automatic", "safeModes", json!(["auto"])),
        (
            "override",
            "arguments",
            json!(["-dangerously-skip-permissions=true"]),
        ),
        ("unexpected", "cacheWarm", json!({})),
        ("invisible", "name", json!("bad\u{200b}name")),
        ("first", "name", json!("Same")),
        ("second", "name", json!("same")),
    ] {
        let mut item = valid.clone();
        item["name"] = json!(key);
        item[field] = value;
        custom[key] = item;
    }
    section["custom"] = custom;
    std::fs::write(
        crate::router_settings_path(root.path()),
        json!({"providers":section}).to_string(),
    )
    .unwrap();
    let config = crate::load_or_create_provider_settings(root.path()).unwrap();
    let launches = config.custom_startups(Path::new("/r"));
    assert!(!format!("{config:?} {launches:?}").contains("private-canary"));
    assert_eq!(launches.len(), 9);
    for (key, result) in launches {
        match key.as_str() {
            "demo" => assert!(matches!(
                result,
                Ok(Some(ExternalProviderStartup::Launch(_)))
            )),
            "Bad" => assert!(result.is_err()),
            _ => assert!(matches!(
                result,
                Ok(Some(ExternalProviderStartup::Unavailable { .. }))
            )),
        }
    }
}

#[test]
fn only_six_host_variables_are_removed_and_overrides_win() {
    let excluded = [
        "CODEX_THREAD_ID",
        "CLAUDE_CODE_SESSION_ID",
        "CURSOR_CONVERSATION_ID",
        "ANTIGRAVITY_CONVERSATION_ID",
        "SWITCHBOARD_SESSION_ID",
        "CODEX_ROUTER_HOST_INHERITED_LOCK",
    ];
    let host = excluded
        .into_iter()
        .chain(["PATH", "HOME", "SSH_AUTH_SOCK", "EXTRA"])
        .map(|k| (k.into(), "host".into()));
    let actual =
        launch_environment(host, BTreeMap::from([("EXTRA".into(), "override".into())])).unwrap();
    assert_eq!(
        actual,
        [
            ("EXTRA", "override"),
            ("HOME", "host"),
            ("PATH", "host"),
            ("SSH_AUTH_SOCK", "host")
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
    );
}

#[test]
fn socket_limit_counts_the_full_path_in_bytes() {
    let root = Path::new("/é");
    let max = longest_id(root);
    let fits: CustomAgentId = "x".repeat(32).parse().unwrap();
    let extra = max - 32;
    let root = root.join("a".repeat(extra - 1));
    assert_eq!(longest_id(&root), 32);
    let root = PathBuf::from(format!("{}x", root.display()));
    assert_eq!(longest_id(&root), 31);
    assert!(fits.as_str().len() > longest_id(&root));
    assert_eq!("x".repeat(31).len(), longest_id(&root));
}

#[test]
fn malformed_arguments_never_reach_diagnostics_and_rejected_names_use_the_id() {
    let mut section = serde_json::to_value(crate::ProviderConfigurationEntries::default()).unwrap();
    let entry = |name: &str| json!({"name":name,"enabled":true,"executable":"node","arguments":[]});
    let mut custom = json!({"duplicate":entry("Twin"),"twin":entry("twin")});
    let canary = "--key=private-argument-canary";
    let malformed = [
        ("name", json!([canary]), "name must be a string"),
        ("enabled", json!(canary), "enabled must be a boolean"),
        ("executable", json!([canary]), "executable must be a string"),
        (
            "arguments",
            json!(canary),
            "arguments must be an array of strings",
        ),
        (
            "environment",
            json!({"HOME":[canary]}),
            "environment variable \"HOME\" must be a string",
        ),
        (
            "safeModes",
            json!(canary),
            "safeModes must be an array of strings",
        ),
        ("extras", json!(canary), "extras must be an object"),
        (
            "extras",
            json!({"steer":canary}),
            "extras must specify only steer (secondPrompt), compactCommand (a slash command) or toolSchemaPatterns (re2)",
        ),
    ];
    let mut expected = BTreeMap::new();
    for (index, (field, value, reason)) in malformed.into_iter().enumerate() {
        let id = format!("malformed-{index}");
        let mut item = entry("Private");
        item[field] = value;
        custom[&id] = item;
        expected.insert(id, reason);
    }
    for reserved in ["Codex", "Claude", "Claude Code", "Cursor", "Antigravity"] {
        custom[reserved.to_lowercase().replace(' ', "-")] = entry(reserved);
    }
    section["custom"] = custom;
    let config: crate::ProviderConfigurationEntries = serde_json::from_value(section).unwrap();
    let starts = config.custom_startups(Path::new("/r"));
    assert_eq!(starts.len(), 7 + expected.len());
    assert!(!format!("{starts:?}").contains(canary));
    for (key, start) in starts {
        let Ok(Some(ExternalProviderStartup::Unavailable {
            provider: LaunchProvider::Custom { name, .. },
            reason,
            ..
        })) = start
        else {
            panic!("invalid agent {key} must be unavailable")
        };
        if let Some(message) = expected.remove(&key) {
            assert_eq!(String::from(reason), message, "{key}");
        } else {
            assert_eq!(name.as_str(), key);
        }
    }
    assert!(expected.is_empty());
}

#[test]
fn executable_lookup_uses_the_agents_effective_search_path() {
    use std::os::unix::fs::PermissionsExt as _;
    let bin = tempfile::tempdir().unwrap();
    let program = bin.path().join("configured-tool");
    std::fs::write(&program, b"fixture").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let raw = RawAgent(
        json!({"name":"Runner","enabled":true,"arguments":[],"executable":"configured-tool","environment":{"PATH":bin.path()}}),
    );
    let startup = raw
        .parse()
        .unwrap()
        .launch("runner".parse().unwrap(), Path::new("/r"))
        .unwrap();
    assert!(
        matches!(startup,ExternalProviderStartup::Launch(binding) if binding.launch.executable==program)
    );
}

#[test]
fn disabled_names_do_not_block_an_enabled_agent() {
    let mut section = serde_json::to_value(crate::ProviderConfigurationEntries::default()).unwrap();
    let agent = |enabled| json!({"name":"Atlas","enabled":enabled,"executable":"/opt/test/agent","arguments":[]});
    section["custom"] = json!({"active":agent(true),"inactive":agent(false)});
    let entries: crate::ProviderConfigurationEntries = serde_json::from_value(section).unwrap();
    let starts = entries.custom_startups(Path::new("/r"));
    assert!(matches!(
        &starts[..],
        [
            (_, Ok(Some(ExternalProviderStartup::Launch(_)))),
            (_, Ok(None))
        ]
    ));
}

#[cfg(unix)]
#[test]
fn non_utf8_environment_leaves_other_names_and_overrides_available() {
    use std::os::unix::ffi::OsStringExt;
    let invalid = OsString::from_vec(vec![0xff]);
    let host = [
        (invalid.clone(), "private".into()),
        ("INVALID".into(), invalid),
        ("GOOD".into(), "present".into()),
    ];
    let actual = launch_environment(
        host.into_iter(),
        BTreeMap::from([("EXTRA".into(), "set".into())]),
    )
    .unwrap();
    assert_eq!(
        actual,
        [
            ("EXTRA".into(), "set".into()),
            ("GOOD".into(), "present".into())
        ]
    );
}

#[test]
fn refused_environment_variable_names_the_key_and_never_its_value() {
    for key in ["CODEX_THREAD_ID", "BAD=KEY", "VALID"] {
        let value = if key == "VALID" {
            "canary\0value"
        } else {
            "canary"
        };
        let error = launch_environment(
            std::iter::empty(),
            BTreeMap::from([(key.into(), value.into())]),
        )
        .unwrap_err();
        assert!(error.contains(key));
        assert!(!error.contains("canary"));
    }
}
