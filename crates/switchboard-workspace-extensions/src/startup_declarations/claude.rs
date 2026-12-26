//! Claude Code reads fixed places and what the manifest names, and merges both.
use super::{
    DeclaredFiles, StartupKind, Startups, claude_skills, declared_files::manifest_path, list,
    named_servers, object, required_text, unknown_form,
};
use crate::{PluginError, PluginProgram};
use serde_json::{Map, Value};

/// Edition 2 added the commands inside skills and command files.
pub(super) const RULES: (&str, u32) = ("2.1.358", 2);
const MANIFEST: &str = PluginProgram::Claude.manifest_path();
const HOOKS: &str = "hooks/hooks.json";
const MCP: &str = ".mcp.json";
const LSP: &str = ".lsp.json";
const MONITORS: &str = "monitors/monitors.json";
const SETTINGS: &str = "settings.json";

pub(super) fn read(
    files: &DeclaredFiles<'_>,
    manifest: &Map<String, Value>,
    found: &mut Startups,
) -> Result<(), PluginError> {
    merged(
        files,
        HOOKS,
        manifest.get("hooks"),
        found,
        hooks_file,
        hook_events,
    )?;
    merged(
        files,
        MCP,
        manifest.get("mcpServers"),
        found,
        mcp_file,
        mcp_servers,
    )?;
    merged(
        files,
        LSP,
        manifest.get("lspServers"),
        found,
        language_servers,
        language_servers,
    )?;
    monitors(files, manifest, found)?;
    claude_skills::read(files, manifest, MANIFEST, found)?;
    settings(files)
}

type Reader = fn(&Map<String, Value>, &str, &mut Startups) -> Result<(), PluginError>;

/// The fixed place first, then a path, an inline object, or a list of both.
fn merged(
    files: &DeclaredFiles<'_>,
    fixed: &str,
    declared: Option<&Value>,
    found: &mut Startups,
    in_file: Reader,
    inline: Reader,
) -> Result<(), PluginError> {
    if let Some(fields) = files.read_object_if_present(fixed)? {
        in_file(&fields, fixed, found)?;
    }
    let entries = match declared {
        None => return Ok(()),
        Some(Value::Array(entries)) => entries.as_slice(),
        Some(entry) => std::slice::from_ref(entry),
    };
    for entry in entries {
        match entry {
            Value::String(path) => {
                // A server bundle is an archive. Its command is not readable from here.
                let path = manifest_path(path, MANIFEST)?;
                if !std::path::Path::new(path)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
                {
                    return Err(unknown_form(
                        path,
                        "is not a JSON file, such as a server bundle",
                    ));
                }
                if !path.eq_ignore_ascii_case(fixed) {
                    in_file(&files.read_object(path)?, path, found)?;
                }
            }
            Value::Object(fields) => inline(fields, MANIFEST, found)?,
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {
                return Err(unknown_form(
                    MANIFEST,
                    "declares a part in a form we do not know",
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
    for name in fields.keys() {
        match name.as_str() {
            "hooks" | "description" | "$schema" => {}
            "modules" => {
                return Err(unknown_form(
                    file,
                    "has a mod: code that runs inside Claude Code, which we cannot list",
                ));
            }
            _ => return Err(unknown_form(file, "has a part we do not know")),
        }
    }
    let events = fields
        .get("hooks")
        .ok_or_else(|| unknown_form(file, "has no hooks object"))?;
    hook_events(
        object(events, file, "has hooks in a form we do not know")?,
        file,
        found,
    )
}

fn hook_events(
    events: &Map<String, Value>,
    file: &str,
    found: &mut Startups,
) -> Result<(), PluginError> {
    found.add_hook_events(StartupKind::Hook, events, file)
}

fn mcp_file(
    fields: &Map<String, Value>,
    file: &str,
    found: &mut Startups,
) -> Result<(), PluginError> {
    mcp_servers(named_servers(fields, file)?, file, found)
}

fn mcp_servers(
    servers: &Map<String, Value>,
    file: &str,
    found: &mut Startups,
) -> Result<(), PluginError> {
    for server in servers.values() {
        let server = object(server, file, "has an MCP server in a form we do not know")?;
        let transport = server
            .get("type")
            .map(|_| required_text(server, "type", file))
            .transpose()?;
        match transport {
            None | Some("stdio") => {
                let command = required_text(server, "command", file)?;
                found.add_command(StartupKind::McpServer, command, file);
            }
            Some("http" | "streamable-http" | "sse" | "ws") => {
                // A remote server starts nothing here, except a command for its headers.
                if server.contains_key("headersHelper") {
                    let helper = required_text(server, "headersHelper", file)?;
                    found.add_command(StartupKind::McpServer, helper, file);
                }
            }
            Some(_) => {
                return Err(unknown_form(
                    file,
                    "has an MCP server of a type we do not know",
                ));
            }
        }
    }
    Ok(())
}

fn language_servers(
    servers: &Map<String, Value>,
    file: &str,
    found: &mut Startups,
) -> Result<(), PluginError> {
    for server in servers.values() {
        let server = object(
            server,
            file,
            "has a language server in a form we do not know",
        )?;
        let command = required_text(server, "command", file)?;
        found.add_command(StartupKind::LanguageServer, command, file);
    }
    Ok(())
}

/// Both spellings of the manifest key load. The fixed place counts only without them,
/// but it is read anyway: listing too much is safe.
fn monitors(
    files: &DeclaredFiles<'_>,
    manifest: &Map<String, Value>,
    found: &mut Startups,
) -> Result<(), PluginError> {
    if files.exists(MONITORS)? {
        monitor_list(&files.read(MONITORS)?, MONITORS, found)?;
    }
    let experimental = match manifest.get("experimental") {
        Some(value) => {
            object(value, MANIFEST, "has experimental parts we do not know")?.get("monitors")
        }
        None => None,
    };
    for declared in [experimental, manifest.get("monitors")]
        .into_iter()
        .flatten()
    {
        if let Some(path) = declared.as_str() {
            let path = manifest_path(path, MANIFEST)?;
            if !path.eq_ignore_ascii_case(MONITORS) {
                monitor_list(&files.read(path)?, path, found)?;
            }
        } else {
            monitor_list(declared, MANIFEST, found)?;
        }
    }
    Ok(())
}

fn monitor_list(value: &Value, file: &str, found: &mut Startups) -> Result<(), PluginError> {
    for monitor in list(value, file, "has monitors in a form we do not know")? {
        let monitor = object(monitor, file, "has a monitor in a form we do not know")?;
        let command = required_text(monitor, "command", file)?;
        found.add_command(StartupKind::Monitor, command, file);
    }
    Ok(())
}

/// A plugin's settings can start a status line command. Only the choice of an agent is known.
fn settings(files: &DeclaredFiles<'_>) -> Result<(), PluginError> {
    let Some(fields) = files.read_object_if_present(SETTINGS)? else {
        return Ok(());
    };
    if fields
        .keys()
        .any(|name| !matches!(name.as_str(), "agent" | "$schema"))
    {
        return Err(unknown_form(
            SETTINGS,
            "has settings that can start a command, such as a status line",
        ));
    }
    Ok(())
}
