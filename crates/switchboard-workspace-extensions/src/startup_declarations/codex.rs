//! Codex reads its own manifest, unless a root `plugin.json` declares the open
//! Agent Plugins format. Then that one wins and names other places.
use super::{
    DeclaredFiles, StartupKind, Startups,
    declared_files::manifest_path,
    named_servers, object, required_text, unknown_form,
    yaml_key::{can_spell, values_of_key},
};
use crate::{PluginError, PluginProgram};
use serde_json::{Map, Value};

/// Edition 2 added the servers that a skill asks Codex to install.
pub(super) const RULES: (&str, u32) = ("0.179.0", 2);
const MANIFEST: &str = PluginProgram::Codex.manifest_path();
const HOOKS: &str = "hooks/hooks.json";
const MCP: &str = ".mcp.json";
const OPEN_MANIFEST: &str = "plugin.json";
const OPEN_MCP: &str = "mcp.json";
const OPEN_FORMAT: &str = "https://agent-plugins.org/schemas/";
const KNOWN_OPEN_FORMAT: &str = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json";
const OPEN_EXTENSION: &str = "com.openai";

pub(super) fn read(
    files: &DeclaredFiles<'_>,
    manifest: &Map<String, Value>,
    found: &mut Startups,
) -> Result<(), PluginError> {
    skill_servers(files, found)?;
    // Codex treats an unreadable root manifest as one of another program.
    let open = match files.exists(OPEN_MANIFEST)? {
        true => files.read_object(OPEN_MANIFEST).ok(),
        false => None,
    };
    let schema = open
        .as_ref()
        .and_then(|open| open.get("$schema"))
        .and_then(Value::as_str)
        .filter(|schema| schema.starts_with(OPEN_FORMAT));
    let Some((open, schema)) = open.as_ref().zip(schema) else {
        hooks(files, manifest.get("hooks"), MANIFEST, Some(HOOKS), found)?;
        return own_servers(files, manifest.get("mcpServers"), found);
    };
    if schema != KNOWN_OPEN_FORMAT {
        return Err(unknown_form(
            OPEN_MANIFEST,
            "uses a version of the Agent Plugins format that we do not know",
        ));
    }
    if files.exists(OPEN_MCP)? {
        servers(&files.read_object(OPEN_MCP)?, OPEN_MCP, found)?;
    }
    let extension = open
        .get("extensions")
        .and_then(|extensions| extensions.get(OPEN_EXTENSION));
    if let Some(extension) = extension {
        let extension = object(extension, OPEN_MANIFEST, "has a Codex part we do not know")?;
        hooks(files, extension.get("hooks"), OPEN_MANIFEST, None, found)?;
    }
    Ok(())
}

/// `agents/openai.yaml` beside a skill can name MCP servers. Codex installs and starts them
/// when the skill is used, for its own clients without a question if approvals are off.
fn skill_servers(files: &DeclaredFiles<'_>, found: &mut Startups) -> Result<(), PluginError> {
    const FORM: &str = "declares what the skill needs in a form we do not know";
    for folder in files.folders()? {
        let path = DeclaredFiles::below(&folder, "agents/openai.yaml");
        if !files.exists(&DeclaredFiles::below(&folder, "SKILL.md"))? || !files.exists(&path)? {
            continue;
        }
        let text = files.read_text(&path)?;
        // Only a server with a command starts a program here.
        if !can_spell(&text, "command") {
            continue;
        }
        let needs = values_of_key(&text, "dependencies").map_err(|_| unknown_form(&path, FORM))?;
        for need in needs.iter().filter(|need| !need.is_null()) {
            let Some(tools) = object(need, &path, FORM)?.get("tools") else {
                continue;
            };
            for tool in super::list(tools, &path, FORM)? {
                let tool = object(tool, &path, FORM)?;
                if tool.contains_key("command") {
                    let command = required_text(tool, "command", &path)?;
                    found.add_command(StartupKind::McpServer, command, &path);
                }
            }
        }
    }
    Ok(())
}

/// A path, a list of paths, an inline file, or a list of those. Without any, the fixed place.
fn hooks(
    files: &DeclaredFiles<'_>,
    declared: Option<&Value>,
    manifest: &str,
    fixed: Option<&str>,
    found: &mut Startups,
) -> Result<(), PluginError> {
    let entries = match declared {
        None => {
            if let Some(fixed) = fixed
                && let Some(fields) = files.read_object_if_present(fixed)?
            {
                hooks_file(&fields, fixed, found)?;
            }
            return Ok(());
        }
        Some(Value::Array(entries)) => entries.as_slice(),
        Some(entry) => std::slice::from_ref(entry),
    };
    for entry in entries {
        match entry {
            Value::String(path) => {
                let path = manifest_path(path, manifest)?;
                hooks_file(&files.read_object(path)?, path, found)?;
            }
            Value::Object(fields) => hooks_file(fields, manifest, found)?,
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {
                return Err(unknown_form(
                    manifest,
                    "declares hooks in a form we do not know",
                ));
            }
        }
    }
    Ok(())
}

fn hooks_file(
    fields: &Map<String, Value>,
    file: &str,
    found: &mut Startups,
) -> Result<(), PluginError> {
    if fields
        .keys()
        .any(|name| !matches!(name.as_str(), "hooks" | "description"))
    {
        return Err(unknown_form(file, "has a part that Codex does not know"));
    }
    let Some(events) = fields.get("hooks") else {
        return Ok(());
    };
    let events = object(events, file, "has hooks in a form we do not know")?;
    found.add_hook_events(StartupKind::Hook, events, file)
}

fn own_servers(
    files: &DeclaredFiles<'_>,
    declared: Option<&Value>,
    found: &mut Startups,
) -> Result<(), PluginError> {
    match declared {
        None => match files.read_object_if_present(MCP)? {
            Some(fields) => servers(&fields, MCP, found),
            None => Ok(()),
        },
        Some(Value::String(path)) => {
            let path = manifest_path(path, MANIFEST)?;
            servers(&files.read_object(path)?, path, found)
        }
        Some(Value::Object(fields)) => servers(fields, MANIFEST, found),
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_)) => Err(
            unknown_form(MANIFEST, "declares MCP servers in a form we do not know"),
        ),
    }
}

fn servers(
    fields: &Map<String, Value>,
    file: &str,
    found: &mut Startups,
) -> Result<(), PluginError> {
    for server in named_servers(fields, file)?.values() {
        let server = object(server, file, "has an MCP server in a form we do not know")?;
        if server.contains_key("command") {
            let command = required_text(server, "command", file)?;
            found.add_command(StartupKind::McpServer, command, file);
        } else if server.contains_key("url") {
            if server.contains_key("http_headers_helper") {
                let helper = required_text(server, "http_headers_helper", file)?;
                found.add_command(StartupKind::McpServer, helper, file);
            }
        } else {
            return Err(unknown_form(
                file,
                "has an MCP server of a type we do not know",
            ));
        }
    }
    Ok(())
}
