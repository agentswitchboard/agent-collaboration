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

#[test]
fn a_persons_deny_or_ask_under_a_plain_name_holds_for_the_session_server_too() {
    let before = json!({"permissions": {
        "allow": ["mcp__agent-router-session__*"],
        "deny": ["mcp__agent-router-session__session_rename", "Bash(rm:*)", "mcp__agent-router-*", 3],
        "ask": ["mcp__agent-router-workspace", "mcp__router-workspace", "mcp__agent-router-connectors__x"]
    }});
    let mut settings = before.as_object().unwrap().clone();
    restrict_session_servers_in_claude(&mut settings);
    let after = &settings["permissions"];
    assert_eq!(after["allow"], before["permissions"]["allow"]);
    assert_eq!(
        after["deny"],
        json!([
            "mcp__agent-router-session__session_rename",
            "Bash(rm:*)",
            "mcp__agent-router-*",
            3,
            "mcp__router-session__session_rename",
            "mcp__router-*"
        ])
    );
    assert_eq!(after["ask"], before["permissions"]["ask"], "it was there");
    let once = settings.clone();
    restrict_session_servers_in_claude(&mut settings);
    assert_eq!(settings, once, "twice is once");
}

#[test]
fn a_rule_of_ours_is_known_to_be_held_back_by_a_wider_or_a_narrower_one() {
    let held = |rule: &str, ours: &str| {
        claude_rule_is_restricted(&json!({"permissions": {"deny": [rule]}}), ours)
    };
    for (rule, ours) in [
        ("Bash(agent-collaboration:*)", "Bash(agent-collaboration:*)"),
        (
            "Bash(agent-collaboration message send:*)",
            "Bash(agent-collaboration:*)",
        ),
        ("Bash(codex-router:*)", "Bash(codex-router doctor:*)"),
        ("Bash(codex-router *)", "Bash(codex-router doctor:*)"),
        ("Bash", "Bash(codex-router doctor:*)"),
        ("mcp__router-session", "mcp__router-session__*"),
        ("mcp__router-session__x", "mcp__router-session__*"),
    ] {
        assert!(held(rule, ours), "{rule} {ours}");
    }
    for (rule, ours) in [
        ("Bash(agent-collab:*)", "Bash(agent-collaboration:*)"),
        ("Bash(codex-router host:*)", "Bash(codex-router doctor:*)"),
        ("mcp__router-session-2", "mcp__router-session__*"),
        ("Read", "mcp__router-session__*"),
        ("mcp__router-session", "Bash(codex-router doctor:*)"),
    ] {
        assert!(!held(rule, ours), "{rule} {ours}");
    }
}
