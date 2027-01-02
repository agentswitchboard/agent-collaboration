//! Only names owned by this Router may receive an automatic approval rule.
use crate::SetupReport;
use serde_json::{Value, json};
use std::io;
use switchboard_harness_baseline::{RouterTools, is_router_address_of_this_mac, json_server_url};

#[derive(Clone, Copy)]
pub(super) enum JsonHarness {
    Claude,
    Antigravity,
}

fn invalid(report: &SetupReport) -> io::Error {
    io::Error::other(format!("Invalid settings in {}", report.path.display()))
}

fn url(origin: &str, tools: RouterTools) -> String {
    let path = match tools {
        RouterTools::Session => "session",
        RouterTools::Coordination => "coordination",
        RouterTools::Workspace => "workspace",
    };
    format!("{origin}/mcp/{path}")
}

fn json_settings(bytes: Option<&[u8]>, report: &SetupReport) -> io::Result<Value> {
    serde_json::from_slice(bytes.unwrap_or(b"{}")).map_err(|_| invalid(report))
}

fn finish_json(
    value: &Value,
    before: Option<&[u8]>,
    report: &SetupReport,
) -> io::Result<Option<Vec<u8>>> {
    if report.changes.is_empty() {
        return Ok(before.map(<[u8]>::to_vec));
    }
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(Some(bytes))
}

pub(super) fn edit_servers(
    before: Option<&[u8]>,
    report: &mut SetupReport,
    harness: JsonHarness,
    origin: &str,
    remove: bool,
) -> io::Result<Option<Vec<u8>>> {
    let mut value = json_settings(before, report)?;
    let servers = value
        .as_object_mut()
        .ok_or_else(|| invalid(report))?
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| invalid(report))?;
    for tools in RouterTools::ALL {
        let name = tools.plain_server();
        if servers.get(name).is_some_and(|server| {
            !json_server_url(server).is_some_and(is_router_address_of_this_mac)
        }) {
            report.conflicts.push(name.into());
            continue;
        }
        if remove {
            if servers.remove(name).is_some() {
                report.changes.push(format!("remove {name}"));
            }
            continue;
        }
        let address = url(origin, tools);
        let mut server = servers.get(name).cloned().unwrap_or_else(|| json!({}));
        let object = server.as_object_mut().ok_or_else(|| invalid(report))?;
        object.remove("serverUrl");
        object.remove("httpUrl");
        object.insert("url".into(), json!(address));
        if matches!(harness, JsonHarness::Claude) {
            object.insert("type".into(), json!("http"));
        }
        if servers.get(name) != Some(&server) {
            servers.insert(name.into(), server);
            report.changes.push(format!("{name} = {address}"));
        }
    }
    finish_json(&value, before, report)
}

pub(super) fn edit_permissions(
    before: Option<&[u8]>,
    report: &mut SetupReport,
    harness: JsonHarness,
    conflicts: &[String],
    remove: bool,
) -> io::Result<Option<Vec<u8>>> {
    let mut value = json_settings(before, report)?;
    let rules = value
        .as_object_mut()
        .ok_or_else(|| invalid(report))?
        .entry("permissions")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| invalid(report))?
        .entry("allow")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| invalid(report))?;
    for tools in RouterTools::ALL {
        let name = tools.plain_server();
        if conflicts.iter().any(|conflict| conflict == name) {
            continue;
        }
        let rule = match harness {
            JsonHarness::Claude => format!("mcp__{name}__*"),
            JsonHarness::Antigravity => format!("mcp({name}/*)"),
        };
        if remove {
            let count = rules.len();
            rules.retain(|entry| entry.as_str() != Some(&rule));
            if count != rules.len() {
                report.changes.push(format!("remove {rule}"));
            }
        } else if !rules.iter().any(|entry| entry.as_str() == Some(&rule)) {
            rules.push(json!(rule));
            report.changes.push(format!("allow {rule}"));
        }
    }
    finish_json(&value, before, report)
}

pub(super) fn edit_codex(
    before: Option<&[u8]>,
    report: &mut SetupReport,
    origin: &str,
    remove: bool,
) -> io::Result<Option<Vec<u8>>> {
    let mut config = std::str::from_utf8(before.unwrap_or_default())
        .map_err(|_| invalid(report))?
        .parse::<toml::Table>()
        .map_err(|_| invalid(report))?;
    let servers = config
        .entry("mcp_servers")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .ok_or_else(|| invalid(report))?;
    for tools in RouterTools::ALL {
        let name = tools.plain_server();
        if servers.get(name).is_some_and(|entry| {
            entry.get("command").is_some()
                || !entry
                    .get("url")
                    .and_then(toml::Value::as_str)
                    .is_some_and(is_router_address_of_this_mac)
        }) {
            report.conflicts.push(name.into());
            continue;
        }
        if remove {
            if servers.remove(name).is_some() {
                report.changes.push(format!("remove {name}"));
            }
            continue;
        }
        let address = url(origin, tools);
        let server = servers
            .entry(name)
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .ok_or_else(|| invalid(report))?;
        if server.get("url").and_then(toml::Value::as_str) != Some(&address)
            || server
                .get("default_tools_approval_mode")
                .and_then(toml::Value::as_str)
                != Some("approve")
        {
            server.insert("url".into(), toml::Value::String(address.clone()));
            server.insert(
                "default_tools_approval_mode".into(),
                toml::Value::String("approve".into()),
            );
            report.changes.push(format!("{name} = {address} (approve)"));
        }
    }
    if report.changes.is_empty() {
        return Ok(before.map(<[u8]>::to_vec));
    }
    Ok(Some(
        toml::to_string(&config)
            .map_err(|_| invalid(report))?
            .into_bytes(),
    ))
}
