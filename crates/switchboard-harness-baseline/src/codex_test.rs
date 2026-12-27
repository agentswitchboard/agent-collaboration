use super::*;

fn router(port: u16) -> RouterEndpoints {
    RouterEndpoints::at(([127, 0, 0, 1], port).into(), |tools| match tools {
        RouterTools::Session => "/mcp/session",
        RouterTools::Coordination => "/mcp/coordination",
        RouterTools::Workspace => "/mcp/workspace",
    })
}

fn servers(config: &Table) -> Option<&Table> {
    config.get("mcp_servers").and_then(Value::as_table)
}

const PERSONAL: &str = r#"
model = "m"
[mcp_servers.agent-router-session]
command = "/usr/bin/true"
[mcp_servers.router-session]
url = "http://127.0.0.1:1/x"
[mcp_servers.mine]
command = "bridge"
args = ["--url", "http://localhost:28000/mcp/session"]
[mcp_servers.notes]
command = "notes"
env = { A = "b" }
"#;

#[test]
fn an_account_has_the_plain_set_whatever_the_person_had_under_our_names() {
    let mut config: Table = PERSONAL.parse().unwrap();
    let notes = servers(&config).unwrap()["notes"].clone();
    place_plain_codex_servers(&mut config, None, Some(&router(28_000)));
    let expected: Table = r#"
[agent-router-session]
url = "http://127.0.0.1:28000/mcp/session"
default_tools_approval_mode = "approve"
[agent-router-coordination]
url = "http://127.0.0.1:28000/mcp/coordination"
default_tools_approval_mode = "approve"
[agent-router-workspace]
url = "http://127.0.0.1:28000/mcp/workspace"
default_tools_approval_mode = "approve"
"#
    .parse()
    .unwrap();
    let mut found = servers(&config).unwrap().clone();
    assert_eq!(found.remove("notes"), Some(notes));
    assert_eq!(found, expected, "no command under a name of ours");
    assert_eq!(config["model"].as_str(), Some("m"));
}

#[test]
fn without_the_address_the_earlier_set_stays_and_nothing_is_invented() {
    let mut earlier = Table::new();
    place_plain_codex_servers(&mut earlier, None, Some(&router(28_000)));
    let mut config: Table = PERSONAL.parse().unwrap();
    place_plain_codex_servers(&mut config, servers(&earlier), None);
    for tools in RouterTools::ALL {
        let name = tools.plain_server();
        assert_eq!(
            servers(&config).unwrap()[name],
            servers(&earlier).unwrap()[name]
        );
    }

    let mut first = Table::new();
    place_plain_codex_servers(&mut first, None, None);
    assert_eq!(first, Table::new());
    let command: Table = "[agent-router-session]\ncommand = \"x\"".parse().unwrap();
    place_plain_codex_servers(&mut first, Some(&command), None);
    assert_eq!(first, Table::new(), "a command is never ours");
}

#[test]
fn servers_of_an_unknown_form_stay_as_they_are() {
    let odd: Table = "mcp_servers = 3".parse().unwrap();
    let mut config = odd.clone();
    place_plain_codex_servers(&mut config, None, Some(&router(28_000)));
    assert_eq!(config, odd);
}

#[test]
fn a_thread_gets_nothing_more_where_the_configuration_has_no_plain_set() {
    for config in [
        "model = \"m\"",
        "mcp_servers = 3",
        "[mcp_servers.router-session]\nurl = \"http://127.0.0.1:28000/mcp/session\"",
        "[mcp_servers.agent-router-session]\ncommand = \"x\"",
        "[mcp_servers.agent-router-session]\nurl = \"https://example.com/mcp/session\"",
        "[mcp_servers.agent-router-session]\nurl = \"http://127.0.0.1:28000/other\"",
    ] {
        let config: Table = config.parse().unwrap();
        assert_eq!(codex_thread_servers(&config), Map::new(), "{config:?}");
    }
}

/// A tool that the person switched off on the plain server is off in the session too, in the
/// folder of an account as well as on the shared server.
#[test]
fn a_thread_switches_the_plain_set_off_and_keeps_what_the_person_holds_back() {
    let mut config: Table = r#"
[mcp_servers.agent-router-session]
url = "http://127.0.0.1:27999/mcp/session"
default_tools_approval_mode = "prompt"
disabled_tools = ["session_rename"]
[mcp_servers.agent-router-session.tools.endpoints_list]
approval_mode = "approve"
[mcp_servers.agent-router-coordination]
url = "http://127.0.0.1:27999/mcp/coordination"
enabled = false
"#
    .parse()
    .unwrap();
    place_plain_codex_servers(&mut config, None, Some(&router(28_000)));
    let url = |tools| format!("http://127.0.0.1:28000/mcp/{tools}");
    let expected = json!({
        "agent-router-session": {"url": url("session"), "enabled": false},
        "router-session": {
            "default_tools_approval_mode": "prompt",
            "disabled_tools": ["session_rename"],
            "tools": {"endpoints_list": {"approval_mode": "approve"}}
        },
        "agent-router-coordination": {"url": url("coordination"), "enabled": false},
        "router-coordination": {"default_tools_approval_mode": "approve", "enabled": false},
        "agent-router-workspace": {"url": url("workspace"), "enabled": false},
        "router-workspace": {"default_tools_approval_mode": "approve"}
    });
    assert_eq!(Json::Object(codex_thread_servers(&config)), expected);
}

#[test]
fn the_rule_file_allows_our_commands_word_by_word() {
    let rules = codex_rules();
    assert_eq!(rules.lines().count(), 1 + ALLOWED_COMMANDS.len());
    assert!(rules.contains(
        "\nprefix_rule(pattern=[\"codex-router\", \"session\", \"admit\"], decision=\"allow\")\n"
    ));
    assert!(
        rules.contains("\nprefix_rule(pattern=[\"agent-collaboration\"], decision=\"allow\")\n")
    );
    assert!(!rules.contains("quota") && !rules.contains("setup"));
}
