//! Antigravity reads fixed places at the plugin's root. With the open Agent Plugins format
//! the places and the hooks' form differ.
use super::{
    DeclaredFiles, StartupKind, Startups, named_servers, object, required_text, unknown_form,
};
use crate::{PluginError, PluginProgram};
use serde_json::{Map, Value};

pub(super) const RULES: (&str, u32) = ("1.6.4", 1);
const MANIFEST: &str = PluginProgram::Antigravity.manifest_path();
const HOOKS: &str = "hooks.json";
const MCP: &str = "mcp_config.json";
const OPEN_MCP: &str = "mcp.json";
const SIDECARS: [&str; 3] = ["sidecars", "sidecar.json", "sidecars.json"];
const OPEN_FORMATS: [&str; 2] = [
    "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json",
    "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json",
];
const OWN_EXTENSION: &str = "com.google.antigravity";

pub(super) fn read(
    files: &DeclaredFiles<'_>,
    manifest: &Map<String, Value>,
    found: &mut Startups,
) -> Result<(), PluginError> {
    for path in SIDECARS {
        if files.exists(path)? {
            return Err(unknown_form(
                path,
                "is a sidecar: a background program of Antigravity, which we cannot list",
            ));
        }
    }
    if manifest
        .get("extensions")
        .is_some_and(|extensions| extensions.get(OWN_EXTENSION).is_some())
    {
        return Err(unknown_form(
            MANIFEST,
            "has an Antigravity part we do not know",
        ));
    }
    let schema = match manifest.get("$schema") {
        None => None,
        Some(schema) => Some(
            schema
                .as_str()
                .filter(|schema| OPEN_FORMATS.contains(schema))
                .ok_or_else(|| unknown_form(MANIFEST, "uses a format that we do not know"))?,
        ),
    };
    if let Some(hooks) = files.read_object_if_present(HOOKS)? {
        if schema.is_some() {
            open_hooks(&hooks, found)?;
        } else {
            named_hooks(&hooks, found)?;
        }
    }
    // Both files are read in both formats: listing too much is safe.
    for path in [MCP, OPEN_MCP] {
        if let Some(fields) = files.read_object_if_present(path)? {
            servers(&fields, path, found)?;
        }
    }
    Ok(())
}

fn open_hooks(fields: &Map<String, Value>, found: &mut Startups) -> Result<(), PluginError> {
    if fields
        .keys()
        .any(|name| !matches!(name.as_str(), "$schema" | "description" | "hooks"))
    {
        return Err(unknown_form(HOOKS, "has a part we do not know"));
    }
    match fields.get("hooks") {
        Some(events) => hook_events(events, found),
        None => Err(unknown_form(HOOKS, "has no hooks object")),
    }
}

/// `{hook name: {Event: […], enabled}}`. A hook that is switched off is listed as well.
fn named_hooks(hooks: &Map<String, Value>, found: &mut Startups) -> Result<(), PluginError> {
    hooks.values().try_for_each(|hook| hook_events(hook, found))
}

/// Some events hold handlers directly, others hold groups of them.
fn hook_events(events: &Value, found: &mut Startups) -> Result<(), PluginError> {
    const FORM: &str = "has hooks in a form we do not know";
    for (event, entries) in object(events, HOOKS, FORM)? {
        if event == "enabled" && entries.is_boolean() {
            continue;
        }
        for entry in super::list(entries, HOOKS, FORM)? {
            let entry = object(entry, HOOKS, FORM)?;
            match entry.get("hooks") {
                Some(handlers) => {
                    for handler in super::list(handlers, HOOKS, FORM)? {
                        hook_handler(object(handler, HOOKS, FORM)?, found)?;
                    }
                }
                None => hook_handler(entry, found)?,
            }
        }
    }
    Ok(())
}

fn hook_handler(handler: &Map<String, Value>, found: &mut Startups) -> Result<(), PluginError> {
    if handler
        .get("type")
        .is_some_and(|kind| kind.as_str() != Some("command"))
    {
        return Err(unknown_form(HOOKS, "has a hook of a type we do not know"));
    }
    let command = required_text(handler, "command", HOOKS)?;
    found.add_command(StartupKind::Hook, command, HOOKS);
    Ok(())
}

fn servers(
    fields: &Map<String, Value>,
    file: &str,
    found: &mut Startups,
) -> Result<(), PluginError> {
    for (name, server) in named_servers(fields, file)? {
        if name == "$schema" {
            continue;
        }
        let server = object(server, file, "has an MCP server in a form we do not know")?;
        if server.contains_key("command") {
            let command = required_text(server, "command", file)?;
            found.add_command(StartupKind::McpServer, command, file);
        } else if !server.contains_key("url") && !server.contains_key("serverUrl") {
            return Err(unknown_form(
                file,
                "has an MCP server of a type we do not know",
            ));
        }
    }
    Ok(())
}
