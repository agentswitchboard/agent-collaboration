//! Claude Code's settings.

use crate::{
    ALLOWED_COMMANDS, RouterTools,
    settings_rules::{UnexpectedShape, add_allow_rules, settings_rules},
};
use serde_json::{Map, Value};

/// The rules that let Claude use the Router's own tools, under both sets of names, and our
/// commands. The connectors are other people's tools and stay asked for.
pub fn claude_rules() -> impl Iterator<Item = String> {
    let servers = RouterTools::ALL
        .into_iter()
        .flat_map(|tools| [tools.plain_server(), tools.session_server()])
        .map(|server| format!("mcp__{server}__*"));
    let commands = ALLOWED_COMMANDS
        .iter()
        .map(|words| format!("Bash({}:*)", words.join(" ")));
    servers.chain(commands)
}

/// Adds [`claude_rules`] to `settings`.
///
/// # Errors
/// The settings keep their rules in a form that is not known here. They stay as they are.
pub fn allow_in_claude(settings: &mut Map<String, Value>) -> Result<(), UnexpectedShape> {
    add_allow_rules(settings, claude_rules())
}

/// What a person denies, or wants to be asked for, under a plain server's name also holds for
/// the same server under its session name. For settings that only sessions use.
pub fn restrict_session_servers_in_claude(settings: &mut Map<String, Value>) {
    for list in ["deny", "ask"] {
        let Some(rules) = settings
            .get_mut("permissions")
            .and_then(|permissions| permissions.get_mut(list))
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        let session: Vec<Value> = rules
            .iter()
            .filter_map(Value::as_str)
            .filter_map(|rule| rule.strip_prefix("mcp__agent-router-"))
            .filter(|rest| !rest.starts_with("connectors"))
            .map(|rest| Value::String(format!("mcp__router-{rest}")))
            .filter(|rule| !rules.contains(rule))
            .collect();
        rules.extend(session);
    }
}

/// The plain server at `url`, as Claude's settings have it.
#[must_use]
pub fn claude_server(url: &str) -> Value {
    serde_json::json!({"type": "http", "url": url})
}

/// Whether a deny or ask rule in `settings` holds for all or a part of what `allowed`, one of
/// [`claude_rules`], allows. Claude puts such a rule first.
#[must_use]
pub fn claude_rule_is_restricted(settings: &Value, allowed: &str) -> bool {
    let words = |rule: &str| {
        let command = rule.strip_prefix("Bash(")?.strip_suffix(')')?;
        let command = command.strip_suffix(":*").unwrap_or(command);
        let command = command.strip_suffix('*').unwrap_or(command);
        Some(command.trim().to_owned())
    };
    let is_start = |start: &str, of: &str| {
        of.strip_prefix(start)
            .is_some_and(|rest| start.is_empty() || rest.is_empty() || rest.starts_with(' '))
    };
    let restricts = |rule: &str| match (words(rule), words(allowed)) {
        (Some(rule), Some(allowed)) => is_start(&rule, &allowed) || is_start(&allowed, &rule),
        (None, None) => {
            let server = allowed.trim_end_matches("__*");
            rule == "Bash" && allowed.starts_with("Bash")
                || rule
                    .strip_prefix(server)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with("__"))
        }
        (None, Some(_)) => rule == "Bash",
        (Some(_), None) => false,
    };
    ["deny", "ask"]
        .into_iter()
        .any(|list| settings_rules(settings, list).any(restricts))
}

/// The name under which Claude offers `tool` of `server`.
#[must_use]
pub fn claude_tool_name(server: &str, tool: &str) -> String {
    format!("mcp__{server}__{tool}")
}

#[cfg(test)]
#[path = "claude_test.rs"]
mod tests;
