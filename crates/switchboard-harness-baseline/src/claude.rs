//! Claude Code's settings.

use crate::{
    ALLOWED_COMMANDS, RouterTools,
    settings_rules::{UnexpectedShape, add_allow_rules},
};
use serde_json::{Map, Value};

/// Lets Claude use the Router's own tools, under both sets of names, and our commands. The
/// connectors are other people's tools and stay asked for.
///
/// # Errors
/// The settings keep their rules in a form that is not known here. They stay as they are.
pub fn allow_in_claude(settings: &mut Map<String, Value>) -> Result<(), UnexpectedShape> {
    let servers = RouterTools::ALL
        .into_iter()
        .flat_map(|tools| [tools.plain_server(), tools.session_server()])
        .map(|server| format!("mcp__{server}__*"));
    let commands = ALLOWED_COMMANDS
        .iter()
        .map(|words| format!("Bash({}:*)", words.join(" ")));
    add_allow_rules(settings, servers.chain(commands))
}

/// The name under which Claude offers `tool` of `server`.
#[must_use]
pub fn claude_tool_name(server: &str, tool: &str) -> String {
    format!("mcp__{server}__{tool}")
}

#[cfg(test)]
#[path = "claude_test.rs"]
mod tests;
