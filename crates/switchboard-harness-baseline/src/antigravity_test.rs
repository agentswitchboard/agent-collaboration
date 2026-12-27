use super::*;
use serde_json::json;

fn allowed(settings: &Map<String, Value>) -> Vec<&str> {
    let rules = settings["permissions"]["allow"].as_array().unwrap();
    rules.iter().filter_map(Value::as_str).collect()
}

#[test]
fn a_chat_gets_rules_for_the_plain_servers_and_a_session_for_commands_alone() {
    let (mut chat, mut session) = (Map::new(), Map::new());
    allow_in_antigravity_chat(&mut chat).unwrap();
    allow_in_antigravity_session(&mut session).unwrap();
    assert_eq!(
        &allowed(&chat)[..3],
        [
            "mcp(agent-router-session/*)",
            "mcp(agent-router-coordination/*)",
            "mcp(agent-router-workspace/*)"
        ]
    );
    assert_eq!(&allowed(&chat)[3..], allowed(&session));
    assert!(allowed(&session).contains(&"command(codex-router session admit)"));
    assert!(!allowed(&session).iter().any(|rule| rule.starts_with("mcp")));
}

#[test]
fn a_deny_or_ask_rule_under_either_name_leaves_the_answer_to_the_person() {
    let restricts = |list: &str, rule: &str| {
        let settings = json!({"permissions": {list: ["command(ls)", 7, rule]}});
        antigravity_settings_restrict(&settings, "router-session", "endpoints_list")
    };
    for rule in [
        "mcp(router-session/endpoints_list)",
        "mcp(agent-router-session/endpoints_list)",
        "mcp(router-session/*)",
        "mcp(agent-router-session/*)",
        "mcp(agent-router-session)",
        "mcp(*/endpoints_list)",
        "mcp(*)",
        " mcp(*/*) ",
    ] {
        assert!(restricts("deny", rule), "{rule}");
        assert!(restricts("ask", rule), "{rule}");
        assert!(!restricts("allow", rule), "{rule}");
    }
    for rule in [
        "mcp(router-session/session_rename)",
        "mcp(router-workspace/*)",
        "mcp(agent-router-workspace/endpoints_list)",
        "mcp(other/*)",
        "command(*)",
        "router-session/*",
    ] {
        assert!(!restricts("deny", rule), "{rule}");
    }
    for empty in [
        json!({}),
        json!(null),
        json!({"permissions": {"deny": "x"}}),
    ] {
        assert!(!antigravity_settings_restrict(
            &empty,
            "router-session",
            "x"
        ));
    }
}

#[test]
fn the_connectors_server_has_one_name() {
    let settings = json!({"permissions": {"deny": ["mcp(agent-router-connectors/*)"]}});
    assert!(antigravity_settings_restrict(
        &settings,
        "agent-router-connectors",
        "call_tool"
    ));
    assert!(!antigravity_settings_restrict(
        &settings,
        "router-session",
        "call_tool"
    ));
}

#[test]
fn a_rule_of_ours_is_known_to_be_held_back_by_a_wider_or_a_narrower_one() {
    let held = |rule: &str, ours: &str| {
        antigravity_rule_is_restricted(&json!({"permissions": {"ask": [rule]}}), ours)
    };
    for (rule, ours) in [
        ("command(codex-router)", "command(codex-router doctor)"),
        ("command(*)", "command(codex-router doctor)"),
        (
            "command(agent-collaboration message)",
            "command(agent-collaboration)",
        ),
        ("mcp(*)", "mcp(agent-router-session/*)"),
        ("mcp(agent-router-session/x)", "mcp(agent-router-session/*)"),
    ] {
        assert!(held(rule, ours), "{rule} {ours}");
    }
    for (rule, ours) in [
        ("command(codex)", "command(codex-router doctor)"),
        ("mcp(other/*)", "mcp(agent-router-session/*)"),
        (
            "mcp(agent-router-session/*)",
            "command(agent-collaboration)",
        ),
    ] {
        assert!(!held(rule, ours), "{rule} {ours}");
    }
}
