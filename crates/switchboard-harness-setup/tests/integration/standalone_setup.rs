use serde_json::{Value, json};
use std::fs;
use switchboard_harness_setup::{PersonalSettings, SetupAction, configure_tools};

#[test]
fn respects_conflicts_and_restores_exact_originals() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let settings = PersonalSettings::in_home(home.into());
    let root = home.join("router");
    let run = |action| configure_tools(&settings, &root, "http://[::1]:20800", action).unwrap();
    let originals = [
        (
            ".claude.json",
            r#"{"notes":1,"mcpServers":{"agent-router-session":{"command":"user"},"own":{}}}"#,
        ),
        (
            ".claude/settings.json",
            r#"{"permissions":{"allow":["user"]}}"#,
        ),
        (
            ".codex/config.toml",
            "# exact original\nmodel='local'\n[mcp_servers.agent-router-session]\nurl='https://example.org'\n",
        ),
    ];
    for (path, bytes) in originals {
        fs::create_dir_all(home.join(path).parent().unwrap()).unwrap();
        fs::write(home.join(path), bytes).unwrap();
    }
    let preview = run(SetupAction::Show);
    assert_eq!(preview[0].status, "conflict");
    assert_eq!(preview[2].status, "conflict");
    assert!(!root.exists() && !home.join(".gemini").exists());
    let applied = run(SetupAction::Apply);
    let snapshot = || {
        applied
            .iter()
            .map(|report| fs::read(&report.path).unwrap())
            .collect::<Vec<_>>()
    };
    let manifest = root.join("setup-undo.json");
    let backup = fs::read(&manifest).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&manifest).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let contents = snapshot();
    run(SetupAction::Apply);
    assert_eq!(contents, snapshot());
    assert_eq!(fs::read(manifest).unwrap(), backup);
    let json_file = |index: usize| serde_json::from_slice::<Value>(&contents[index]).unwrap();
    assert_eq!(json_file(0)["notes"], 1);
    assert_eq!(
        json_file(0)["mcpServers"]["agent-router-session"],
        json!({"command":"user"})
    );
    assert_eq!(json_file(0)["mcpServers"]["own"], json!({}));
    assert_eq!(
        json_file(1)["permissions"]["allow"],
        json!([
            "user",
            "mcp__agent-router-coordination__*",
            "mcp__agent-router-workspace__*"
        ])
    );
    let codex = std::str::from_utf8(&contents[2])
        .unwrap()
        .parse::<toml::Table>()
        .unwrap();
    assert_eq!(codex["model"].as_str(), Some("local"));
    assert_eq!(
        codex["mcp_servers"]["agent-router-session"]["url"].as_str(),
        Some("https://example.org")
    );
    assert_eq!(
        codex["mcp_servers"]["agent-router-workspace"]["default_tools_approval_mode"].as_str(),
        Some("approve")
    );
    assert_eq!(
        json_file(3)["mcpServers"]["agent-router-session"]["url"],
        "http://[::1]:20800/mcp/session"
    );
    assert_eq!(
        json_file(4)["permissions"]["allow"],
        json!([
            "mcp(agent-router-session/*)",
            "mcp(agent-router-coordination/*)",
            "mcp(agent-router-workspace/*)"
        ])
    );
    run(SetupAction::Undo);
    for (path, bytes) in originals {
        assert_eq!(fs::read(home.join(path)).unwrap(), bytes.as_bytes());
    }
    assert!(!applied[3].path.exists() && !applied[4].path.exists());
}

#[test]
fn cleanup_without_manifest_removes_only_router_entries() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let settings = PersonalSettings::in_home(home.into());
    let path = home.join(".claude.json");
    fs::write(&path,r#"{"mcpServers":{"agent-router-session":{"url":"http://localhost:77/mcp/session"},"agent-router-coordination":{"command":"mine"}}}"#).unwrap();
    assert!(configure_tools(&settings, home, "http://host:42", SetupAction::Apply).is_err());
    configure_tools(&settings, home, "http://localhost:42", SetupAction::Undo).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap(),
        json!({"mcpServers":{"agent-router-coordination":{"command":"mine"}}})
    );
}
