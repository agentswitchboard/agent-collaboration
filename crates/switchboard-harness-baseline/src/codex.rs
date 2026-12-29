//! Codex's settings: what one thread is given beside its own servers.

use crate::{RouterTools, is_router_address_of_this_mac};
use serde_json::{Map, Value as Json, json};
use toml::{Table, Value};

const APPROVAL_KEY: &str = "default_tools_approval_mode";
const APPROVAL: &str = "approve";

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

/// What a thread that gets the session set needs besides it, on a server with the
/// configuration `config`: each plain server that is there is switched off, and what the person
/// set on it holds for its session server.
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

#[cfg(test)]
#[path = "codex_test.rs"]
mod tests;
