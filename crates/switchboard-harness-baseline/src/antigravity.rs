//! Antigravity's settings.

use crate::{
    ALLOWED_COMMANDS, RouterTools,
    settings_rules::{UnexpectedShape, add_allow_rules, settings_rules},
};
use serde_json::{Map, Value};

fn command_rules() -> impl Iterator<Item = String> {
    ALLOWED_COMMANDS
        .iter()
        .map(|words| format!("command({})", words.join(" ")))
}

/// The rules for a chat that a person opens: the Router's servers under their plain names, and
/// our commands.
pub fn antigravity_chat_rules() -> impl Iterator<Item = String> {
    RouterTools::ALL
        .into_iter()
        .map(|tools| format!("mcp({}/*)", tools.plain_server()))
        .chain(command_rules())
}

/// Adds [`antigravity_chat_rules`] to `settings`.
///
/// # Errors
/// The settings keep their rules in a form that is not known here. They stay as they are.
pub fn allow_in_antigravity_chat(settings: &mut Map<String, Value>) -> Result<(), UnexpectedShape> {
    add_allow_rules(settings, antigravity_chat_rules())
}

/// The plain server at `url`, as Antigravity's settings have it.
#[must_use]
pub fn antigravity_server(url: &str) -> Value {
    serde_json::json!({"serverUrl": url})
}

/// Whether a deny or ask rule in `settings` holds for all or a part of what `allowed`, one of
/// [`antigravity_chat_rules`], allows.
#[must_use]
pub fn antigravity_rule_is_restricted(settings: &Value, allowed: &str) -> bool {
    fn inner<'a>(rule: &'a str, kind: &str) -> Option<&'a str> {
        rule.trim()
            .strip_prefix(kind)?
            .strip_prefix('(')?
            .strip_suffix(')')
    }
    let restricts = |rule: &str| {
        if let (Some(rule), Some(allowed)) = (inner(rule, "mcp"), inner(allowed, "mcp")) {
            let server = allowed.trim_end_matches("/*");
            return rule
                .split('/')
                .next()
                .is_some_and(|name| name == "*" || name == server);
        }
        if let (Some(rule), Some(allowed)) = (inner(rule, "command"), inner(allowed, "command")) {
            let starts = |start: &str, of: &str| {
                of.strip_prefix(start)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
            };
            return rule == "*" || starts(rule, allowed) || starts(allowed, rule);
        }
        false
    };
    ["deny", "ask"]
        .into_iter()
        .any(|list| settings_rules(settings, list).any(restricts))
}

/// For the sessions of a managed account: our commands alone. From the second session in one
/// program on, Antigravity adds a hash to a server's name, and no rule but `mcp(*)` matches
/// it. The Router answers for its own tools there.
///
/// # Errors
/// The settings keep their rules in a form that is not known here. They stay as they are.
pub fn allow_in_antigravity_session(
    settings: &mut Map<String, Value>,
) -> Result<(), UnexpectedShape> {
    add_allow_rules(settings, command_rules())
}

/// Whether the person's rules deny `tool` of the session server `server`, or want to be asked
/// for it. A rule under the plain name of the same server counts too. The Router then leaves
/// the answer to the person.
#[must_use]
pub fn antigravity_settings_restrict(settings: &Value, server: &str, tool: &str) -> bool {
    let plain = RouterTools::ALL
        .into_iter()
        .find(|tools| tools.session_server() == server)
        .map(RouterTools::plain_server);
    let is_server = |name: &str| name == "*" || name == server || Some(name) == plain;
    ["deny", "ask"]
        .into_iter()
        .flat_map(|list| settings_rules(settings, list))
        .filter_map(|rule| rule.trim().strip_prefix("mcp(")?.strip_suffix(')'))
        .any(|target| match target.split_once('/') {
            Some((name, tools)) => is_server(name) && (tools == "*" || tools == tool),
            None => is_server(target),
        })
}

/// The name under which Antigravity offers `tool` of `server` in a chat that a person opens.
#[must_use]
pub fn antigravity_tool_name(server: &str, tool: &str) -> String {
    format!("mcp_{server}_{tool}")
}

/// The longest name in a session that the Router starts: from the second session in one
/// program on, `_` and eight digits follow the server's name.
#[must_use]
pub fn antigravity_session_tool_name(server: &str, tool: &str) -> String {
    format!("mcp_{server}_00000000_{tool}")
}

#[cfg(test)]
#[path = "antigravity_test.rs"]
mod tests;
