use super::*;
use serde_json::json;

#[test]
fn only_this_macs_router_under_its_own_names_is_switched_off() {
    let home = tempfile::tempdir().unwrap();
    let settings = PersonalSettings::in_home(home.path().to_owned());
    let with = |text: &str| {
        std::fs::write(home.path().join(".claude.json"), text).unwrap();
        plain_claude_servers(&settings)
    };
    assert_eq!(plain_claude_servers(&settings), Vec::<String>::new());
    let ours =
        |path: &str| json!({"type": "http", "url": format!("http://127.0.0.1:19742/mcp/{path}")});
    let all = json!({"numStartups": 3, "mcpServers": {
        "agent-router-session": ours("session"),
        "agent-router-coordination": ours("coordination"),
        "agent-router-workspace": {"type": "http", "url": "http://localhost:5/mcp/workspace"},
        "agent-router": {"type": "http", "url": "http://127.0.0.1:19742/mcp"},
        "router-session": ours("session"),
        "notes": {"command": "notes"}
    }});
    assert_eq!(
        with(&all.to_string()),
        [
            "agent-router-session",
            "agent-router-coordination",
            "agent-router-workspace"
        ]
    );
    let persons = json!({"mcpServers": {
        "agent-router-session": {"command": "my-own"},
        "agent-router-coordination": {"type": "http", "url": "https://example.com/mcp/coordination"},
        "agent-router-workspace": {"type": "http", "url": "http://127.0.0.1:19742/v1"}
    }});
    assert_eq!(with(&persons.to_string()), Vec::<String>::new());
    for unknown in ["", "{ not json", "[]", r#"{"mcpServers": 3}"#] {
        assert_eq!(with(unknown), Vec::<String>::new(), "{unknown}");
    }
}
