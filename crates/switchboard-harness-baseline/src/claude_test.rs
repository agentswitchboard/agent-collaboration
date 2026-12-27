use super::*;
use serde_json::json;

#[test]
fn the_rules_name_our_servers_and_our_commands_and_nothing_wider() {
    let mut settings = Map::new();
    allow_in_claude(&mut settings).unwrap();
    assert_eq!(
        Value::Object(settings),
        json!({"permissions": {"allow": [
            "mcp__agent-router-session__*",
            "mcp__router-session__*",
            "mcp__agent-router-coordination__*",
            "mcp__router-coordination__*",
            "mcp__agent-router-workspace__*",
            "mcp__router-workspace__*",
            "Bash(agent-collaboration:*)",
            "Bash(agent-sessions:*)",
            "Bash(codex-router session admit:*)",
            "Bash(codex-router session default-workspace show:*)",
            "Bash(codex-router session request-full-access:*)",
            "Bash(codex-router doctor:*)",
            "Bash(codex-router enrollment status:*)",
            "Bash(codex-router host status:*)",
            "Bash(codex-router central machines:*)"
        ]}})
    );
}

#[test]
fn settings_of_an_unknown_form_stay_as_they_are() {
    for odd in [
        json!({"permissions": 3}),
        json!({"permissions": {"allow": "x"}}),
    ] {
        let mut settings = odd.as_object().unwrap().clone();
        assert_eq!(allow_in_claude(&mut settings), Err(UnexpectedShape));
        assert_eq!(Value::Object(settings), odd);
    }
}
