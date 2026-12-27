//! Antigravity's settings.

use crate::{
    ALLOWED_COMMANDS, RouterTools,
    settings_rules::{UnexpectedShape, add_allow_rules},
};
use serde_json::{Map, Value};

fn command_rules() -> impl Iterator<Item = String> {
    ALLOWED_COMMANDS
        .iter()
        .map(|words| format!("command({})", words.join(" ")))
}

/// For a chat that a person opens: the Router's servers under their plain names, and our
/// commands.
///
/// # Errors
/// The settings keep their rules in a form that is not known here. They stay as they are.
pub fn allow_in_antigravity_chat(settings: &mut Map<String, Value>) -> Result<(), UnexpectedShape> {
    let servers = RouterTools::ALL
        .into_iter()
        .map(|tools| format!("mcp({}/*)", tools.plain_server()));
    add_allow_rules(settings, servers.chain(command_rules()))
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
        .filter_map(|list| settings.pointer("/permissions")?.get(list)?.as_array())
        .flatten()
        .filter_map(Value::as_str)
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
