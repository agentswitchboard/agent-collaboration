use super::*;
use serde_json::json;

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

/// A tool that the person switched off on the plain server is off in the session too. The whole
/// server switched off is about the person's own chats: a session keeps its tools.
#[test]
fn a_thread_switches_the_plain_set_off_and_keeps_what_the_person_holds_back() {
    let config: Table = r#"
[mcp_servers.agent-router-session]
url = "http://127.0.0.1:27999/mcp/session"
default_tools_approval_mode = "prompt"
disabled_tools = ["session_rename"]
[mcp_servers.agent-router-session.tools.endpoints_list]
approval_mode = "approve"
[mcp_servers.agent-router-coordination]
url = "http://127.0.0.1:27999/mcp/coordination"
enabled = false
enabled_tools = ["message_send"]
[mcp_servers.agent-router-workspace]
url = "http://127.0.0.1:27999/mcp/workspace"
enabled = false
"#
    .parse()
    .unwrap();
    let url = |tools| format!("http://127.0.0.1:27999/mcp/{tools}");
    let expected = json!({
        "agent-router-session": {"url": url("session"), "enabled": false},
        "router-session": {
            "default_tools_approval_mode": "prompt",
            "disabled_tools": ["session_rename"],
            "tools": {"endpoints_list": {"approval_mode": "approve"}}
        },
        "agent-router-coordination": {"url": url("coordination"), "enabled": false},
        "router-coordination": {
            "enabled_tools": ["message_send"],
            "default_tools_approval_mode": "approve"
        },
        "agent-router-workspace": {"url": url("workspace"), "enabled": false},
        "router-workspace": {"default_tools_approval_mode": "approve"}
    });
    assert_eq!(Json::Object(codex_thread_servers(&config)), expected);
}
