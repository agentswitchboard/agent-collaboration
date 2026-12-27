//! Codex's settings: `config.toml`, its rule files, and what one thread is given.

use crate::{ALLOWED_COMMANDS, RouterEndpoints, RouterTools, is_router_server};
use serde_json::{Map, Value as Json, json};
use toml::{Table, Value};

/// Our file in a Codex home's `rules` folder. It is ours alone.
pub const CODEX_RULES_FILE: &str = "switchboard.rules";

const APPROVAL_KEY: &str = "default_tools_approval_mode";
const APPROVAL: &str = "approve";

/// The content of [`CODEX_RULES_FILE`].
#[must_use]
pub fn codex_rules() -> String {
    let mut rules =
        "# Written by the Switchboard Router. Its next start replaces changes here.\n".to_owned();
    for words in ALLOWED_COMMANDS {
        let words: Vec<_> = words.iter().map(|word| format!("\"{word}\"")).collect();
        rules.push_str(&format!(
            "prefix_rule(pattern=[{}], decision=\"allow\")\n",
            words.join(", ")
        ));
    }
    rules
}

fn targets(entry: &Value) -> impl Iterator<Item = &str> {
    entry.get("url").and_then(Value::as_str).into_iter().chain(
        entry
            .get("args")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    )
}

/// Gives a managed account's configuration the plain set, and no other server of the
/// Router's. While the Router's address is not known, the set `earlier` had stays.
pub fn place_plain_codex_servers(
    config: &mut Table,
    earlier: Option<&Table>,
    router: Option<&RouterEndpoints>,
) {
    let mut servers = match config.remove("mcp_servers") {
        Some(Value::Table(servers)) => servers,
        Some(other) => {
            // Codex refuses it too, and says so itself.
            config.insert("mcp_servers".to_owned(), other);
            return;
        }
        None => Table::new(),
    };
    servers.retain(|name, entry| {
        !is_router_server(name) && !router.is_some_and(|router| router.serves_entry(targets(entry)))
    });
    for tools in RouterTools::ALL {
        let name = tools.plain_server();
        let entry = match router {
            Some(router) => Some(Value::Table(Table::from_iter([
                (
                    "url".to_owned(),
                    Value::String(router.url(tools).to_owned()),
                ),
                (APPROVAL_KEY.to_owned(), Value::String(APPROVAL.to_owned())),
            ]))),
            None => earlier
                .and_then(|servers| servers.get(name))
                .filter(|entry| entry.get("url").is_some())
                .cloned(),
        };
        if let Some(entry) = entry {
            servers.insert(name.to_owned(), entry);
        }
    }
    if !servers.is_empty() {
        config.insert("mcp_servers".to_owned(), Value::Table(servers));
    }
}

/// The plain set switched off, for a thread that gets the session set. The address goes with
/// it: without one, Codex refuses the whole thread if its configuration has no such server.
#[must_use]
pub fn plain_codex_servers_off(router: &RouterEndpoints) -> Map<String, Json> {
    RouterTools::ALL
        .into_iter()
        .map(|tools| {
            (
                tools.plain_server().to_owned(),
                json!({"url": router.url(tools), "enabled": false}),
            )
        })
        .collect()
}

/// Lets a thread use every tool of the server that `entry` describes.
pub fn run_without_asking(entry: &mut Map<String, Json>) {
    entry.insert(APPROVAL_KEY.to_owned(), Json::from(APPROVAL));
}

/// The name under which Codex offers `tool` of `server`.
#[must_use]
pub fn codex_tool_name(server: &str, tool: &str) -> String {
    format!("mcp__{}__{tool}", server.replace('-', "_"))
}

#[cfg(test)]
#[path = "codex_test.rs"]
mod tests;
