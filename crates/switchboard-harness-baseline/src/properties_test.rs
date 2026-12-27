//! What holds for any settings a person can have.
use crate::*;
use hegel::{Hegel, Settings, TestCase, generators as gs};
use reach_test_support::ReachTracker;
use serde_json::{Map, Value, json};
use std::cell::RefCell;

const RULES: [&str; 8] = [
    "mcp__agent-router-session__*",
    "mcp(agent-router-session/*)",
    "mcp(agent-router/*)",
    "Bash(agent-collaboration:*)",
    "command(agent-collaboration)",
    "Bash(rm:*)",
    "",
    "read_url(*)",
];

fn list(case: &TestCase) -> Value {
    let picks = case.draw(gs::vecs(gs::integers::<usize>().max_value(RULES.len() - 1)).max_size(5));
    picks.into_iter().map(|pick| json!(RULES[pick])).collect()
}

/// Settings with any of the rule lists, in any order, among other things.
fn settings(case: &TestCase, reach: &mut ReachTracker) -> Map<String, Value> {
    let mut settings = Map::new();
    settings.insert("theme".into(), json!("dark"));
    if case.draw(gs::booleans()) {
        reach.mark("no rules yet");
        return settings;
    }
    let mut permissions = Map::new();
    permissions.insert("defaultMode".into(), json!("ask"));
    for name in ["deny", "allow", "ask"] {
        if case.draw(gs::booleans()) {
            permissions.insert(name.into(), list(case));
        } else if name == "allow" {
            reach.mark("no allow list");
        }
    }
    settings.insert("permissions".into(), Value::Object(permissions));
    settings.insert("env".into(), json!({"A": "1"}));
    settings
}

#[test]
fn rules_are_added_once_behind_the_persons_and_nothing_else_changes() {
    let reach = RefCell::new(ReachTracker::new(&[
        "no rules yet",
        "no allow list",
        "one of ours was there",
    ]));
    Hegel::new(|case| {
        let before = settings(&case, &mut reach.borrow_mut());
        for (allow, ours) in [
            (allow_in_claude as fn(&mut Map<_, _>) -> _, RULES[0]),
            (allow_in_antigravity_chat, RULES[1]),
            (allow_in_antigravity_session, RULES[4]),
        ] {
            let mut once = before.clone();
            allow(&mut once).unwrap();
            let mut twice = once.clone();
            allow(&mut twice).unwrap();
            assert_eq!(once, twice, "twice is once");

            let rules = |settings: &Map<String, Value>| {
                settings
                    .get("permissions")
                    .and_then(|lists| lists.get("allow")?.as_array().cloned())
                    .unwrap_or_default()
            };
            let (had, has) = (rules(&before), rules(&once));
            assert_eq!(has[..had.len()], had, "the person's rules stay in front");
            assert_eq!(has.iter().filter(|rule| *rule == ours).count().max(1), {
                had.iter().filter(|rule| *rule == ours).count().max(1)
            });
            if had.contains(&json!(ours)) {
                reach.borrow_mut().mark("one of ours was there");
            }
            for added in &has[had.len()..] {
                let added = added.as_str().unwrap();
                assert!(!["mcp(*)", "command(*)", "Bash(*)", "mcp__*"].contains(&added));
            }

            // Take ours out again: what is left is what was there.
            let lists = once["permissions"].as_object_mut().unwrap();
            if before
                .get("permissions")
                .is_some_and(|p| p.get("allow").is_some())
            {
                lists.insert("allow".into(), Value::Array(had));
            } else {
                lists.remove("allow");
            }
            if before.contains_key("permissions") {
                assert_eq!(once, before);
            } else {
                assert_eq!(once.remove("permissions"), Some(json!({})));
                assert_eq!(once, before);
            }
        }
    })
    .settings(Settings::new().test_cases(300))
    .run();
    reach.into_inner().assert_all_reached();
}

#[test]
fn a_codex_configuration_is_compiled_once_and_keeps_every_other_server() {
    const NAMES: [&str; 6] = [
        "agent-router-session",
        "router-session",
        "agent-router",
        "notes",
        "a.b c",
        "agent-router-workspace",
    ];
    let reach = RefCell::new(ReachTracker::new(&[
        "ours was a command",
        "address unknown",
        "kept one",
    ]));
    Hegel::new(|case| {
        let port = case.draw(gs::sampled_from(vec![28_000_u16, 28_001]));
        let router = case
            .draw(gs::booleans())
            .then(|| RouterEndpoints::at(([127, 0, 0, 1], port).into(), |_| "/mcp/x"));
        let mut servers = toml::Table::new();
        for name in NAMES {
            let entry = match case.draw(gs::integers::<u8>().max_value(3)) {
                0 => continue,
                1 => toml::toml! { url = "http://127.0.0.1:28000/mcp/session" },
                2 => toml::toml! { command = "x" },
                _ => toml::toml! { url = "https://example.com/mcp" },
            };
            if name == NAMES[0] && entry.contains_key("command") {
                reach.borrow_mut().mark("ours was a command");
            }
            servers.insert(name.to_owned(), entry.into());
        }
        let mut before = toml::toml! { model = "m" };
        before.insert("mcp_servers".into(), servers.clone().into());
        let mut once = before.clone();
        place_plain_codex_servers(&mut once, None, router.as_ref());
        let mut twice = once.clone();
        let earlier = once.get("mcp_servers").and_then(toml::Value::as_table);
        place_plain_codex_servers(&mut twice, earlier, router.as_ref());
        assert_eq!(once, twice, "twice is once");
        if router.is_none() {
            reach.borrow_mut().mark("address unknown");
        }
        let after = once
            .remove("mcp_servers")
            .unwrap_or(toml::Table::new().into());
        let after = after.as_table().unwrap();
        for (name, entry) in &servers {
            let is_router = is_router_server(name)
                || router.as_ref().is_some_and(|router| {
                    entry
                        .get("url")
                        .is_some_and(|url| router.serves(url.as_str().unwrap()))
                });
            if !is_router {
                assert_eq!(after.get(name), Some(entry), "{name}");
                reach.borrow_mut().mark("kept one");
            }
        }
        for tools in RouterTools::ALL {
            assert!(!after.contains_key(tools.session_server()));
            let plain = after.get(tools.plain_server());
            assert_eq!(plain.is_some(), router.is_some());
            assert!(plain.is_none_or(|entry| entry.get("command").is_none()));
        }
        before.remove("mcp_servers");
        assert_eq!(once, before);
    })
    .settings(Settings::new().test_cases(300))
    .run();
    reach.into_inner().assert_all_reached();
}
