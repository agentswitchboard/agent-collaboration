//! Codex's settings: `config.toml`, its rule files, and what one thread is given.

use crate::{
    ALLOWED_COMMANDS, RouterEndpoints, RouterTools, is_router_server,
    router_servers::is_router_address_of_this_mac,
};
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

/// What a person can have set on a plain server that holds back some of its tools. It holds for
/// the same server in a session too. A plain server that is switched off is not one of these:
/// that is about the person's own chats, and a session needs its tools.
const RESTRICTIONS: [&str; 4] = ["enabled_tools", "disabled_tools", "tools", APPROVAL_KEY];

fn restrictions(entry: &Value) -> impl Iterator<Item = (&'static str, &Value)> {
    RESTRICTIONS
        .into_iter()
        .filter_map(|key| Some((key, entry.get(key)?)))
}

/// The plain server of `tools` in `servers`, unless the person has one of their own there.
fn plain_entry(servers: &Table, tools: RouterTools) -> Option<(&Value, &str)> {
    let entry = servers.get(tools.plain_server())?;
    let url = entry.get("url")?.as_str()?;
    (entry.get("command").is_none() && is_router_address_of_this_mac(url)).then_some((entry, url))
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
    let persons = servers.clone();
    servers.retain(|name, entry| {
        !is_router_server(name) && !router.is_some_and(|router| router.serves_entry(targets(entry)))
    });
    for tools in RouterTools::ALL {
        let url = match router {
            Some(router) => Some(router.url(tools)),
            None => earlier
                .and_then(|servers| plain_entry(servers, tools))
                .map(|(_, url)| url),
        };
        let Some(url) = url else { continue };
        let mut entry = codex_server(url);
        if let Some((persons, _)) = plain_entry(&persons, tools) {
            entry.extend(restrictions(persons).map(|(key, value)| (key.to_owned(), value.clone())));
        }
        servers.insert(tools.plain_server().to_owned(), Value::Table(entry));
    }
    if !servers.is_empty() {
        config.insert("mcp_servers".to_owned(), Value::Table(servers));
    }
}

/// The plain server at `url`, as Codex's configuration has it.
#[must_use]
pub fn codex_server(url: &str) -> Table {
    Table::from_iter([
        ("url".to_owned(), Value::String(url.to_owned())),
        (APPROVAL_KEY.to_owned(), Value::String(APPROVAL.to_owned())),
    ])
}

/// What a thread that gets the session set needs besides it, on a server with the
/// configuration `config`: each plain server that is there is switched off, and its session
/// server runs without a question, except where the person holds it back.
///
/// Empty for a configuration without the plain set. The address goes with `enabled = false`:
/// Codex refuses the whole thread over a server that it knows no address or command of.
#[must_use]
pub fn codex_thread_servers(config: &Table) -> Map<String, Json> {
    let mut settings = Map::new();
    let Some(servers) = config.get("mcp_servers").and_then(Value::as_table) else {
        return settings;
    };
    for tools in RouterTools::ALL {
        let Some((entry, url)) = plain_entry(servers, tools) else {
            continue;
        };
        settings.insert(
            tools.plain_server().to_owned(),
            json!({"url": url, "enabled": false}),
        );
        let mut own = Map::from_iter([(APPROVAL_KEY.to_owned(), Json::from(APPROVAL))]);
        own.extend(
            restrictions(entry).filter_map(|(key, value)| {
                Some((key.to_owned(), serde_json::to_value(value).ok()?))
            }),
        );
        settings.insert(tools.session_server().to_owned(), Json::Object(own));
    }
    settings
}

/// The name under which Codex offers `tool` of `server`.
#[must_use]
pub fn codex_tool_name(server: &str, tool: &str) -> String {
    format!("mcp__{}__{tool}", server.replace('-', "_"))
}

#[cfg(test)]
#[path = "codex_test.rs"]
mod tests;
