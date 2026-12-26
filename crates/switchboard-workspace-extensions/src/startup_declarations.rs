//! What a plugin declares that starts by itself, read from the files on disk.
//!
//! Each program is read the way its own loader reads it: Claude Code 2.1.358,
//! Codex 0.179.0 and Antigravity 1.6.4. A part that starts by itself in a form that is
//! not known here refuses the plugin. It is never listed without that part. A new version
//! of a program can look in more places, so these rules are read again for each version.
mod antigravity;
mod claude;
mod claude_skills;
mod codex;
mod declared_files;
mod program_name;
mod yaml_key;

use crate::{PluginError, PluginName, PluginProgram};
pub use claude_skills::claude_lists_skill;
use declared_files::DeclaredFiles;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StartupKind {
    Hook,
    McpServer,
    LanguageServer,
    Monitor,
    /// A hook that a skill or command file sets while it is in use.
    SkillHook,
    /// A command whose output becomes part of a skill or command file.
    SkillCommand,
}

/// Which loader was read for a list, and which edition of our own rules made it. The
/// number goes up with every change of the rules, also for the same loader.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StartupRules {
    pub loader: String,
    pub edition: u32,
}

/// The rules of this build.
pub(crate) fn startup_rules(program: PluginProgram) -> StartupRules {
    let (loader, edition) = match program {
        PluginProgram::Claude => claude::RULES,
        PluginProgram::Codex => codex::RULES,
        PluginProgram::Antigravity => antigravity::RULES,
    };
    StartupRules {
        loader: loader.to_owned(),
        edition,
    }
}

/// What runs. A command's arguments can hold a secret, so only its program is named.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(tag = "kind", deny_unknown_fields, rename_all = "camelCase")]
pub enum StartedAction {
    Program { name: String },
    WebRequest,
    ModelCall,
    McpTool,
}

/// The order of the fields is the order of the list that a person sees.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DeclaredStartup {
    pub program: PluginProgram,
    pub kind: StartupKind,
    /// Relative to the plugin's folder in the commit.
    pub file: String,
    pub action: StartedAction,
}

/// Whether the plugin carries this program's own manifest.
pub(crate) fn is_packaged_for(root: &Path, program: PluginProgram) -> Result<bool, PluginError> {
    DeclaredFiles::new(root).exists(program.manifest_path())
}

pub(crate) fn declared_startups(
    root: &Path,
    program: PluginProgram,
    name: &PluginName,
) -> Result<Vec<DeclaredStartup>, PluginError> {
    let files = DeclaredFiles::new(root);
    let manifest_path = program.manifest_path();
    let manifest = files.read_object(manifest_path)?;
    // A program loads the plugin under this name. Another one would hide a conflict.
    if manifest
        .get("name")
        .is_some_and(|declared| declared.as_str() != Some(name.as_str()))
    {
        return Err(unknown_form(
            manifest_path,
            "names the plugin differently from the workspace",
        ));
    }
    let mut found = Startups {
        program,
        list: Vec::new(),
    };
    match program {
        PluginProgram::Claude => claude::read(&files, &manifest, &mut found)?,
        PluginProgram::Codex => codex::read(&files, &manifest, &mut found)?,
        PluginProgram::Antigravity => antigravity::read(&files, &manifest, &mut found)?,
    }
    // The JSON library keeps or sorts the names of an object, depending on the build.
    found.list.sort();
    Ok(found.list)
}

/// The reason names the file and the form, never a value from the file.
fn unknown_form(file: &str, form: &str) -> PluginError {
    PluginError::invalid(format!("{file} {form}"))
}

struct Startups {
    program: PluginProgram,
    list: Vec<DeclaredStartup>,
}

impl Startups {
    fn add(&mut self, kind: StartupKind, action: StartedAction, file: &str) {
        self.list.push(DeclaredStartup {
            program: self.program,
            kind,
            action,
            file: file.to_owned(),
        });
    }

    fn add_command(&mut self, kind: StartupKind, command: &str, file: &str) {
        let name = program_name::program_name(command);
        self.add(kind, StartedAction::Program { name }, file);
    }

    /// `{Event: [{matcher, hooks: [handler]}]}`, the form that Claude and Codex share.
    fn add_hook_events(
        &mut self,
        kind: StartupKind,
        events: &Map<String, Value>,
        file: &str,
    ) -> Result<(), PluginError> {
        for groups in events.values() {
            for group in list(groups, file, "has hooks in a form we do not know")? {
                let handlers = group
                    .get("hooks")
                    .ok_or_else(|| unknown_form(file, "has a hook group without hooks"))?;
                for entry in list(handlers, file, "has hooks in a form we do not know")? {
                    let handler = object(entry, file, "has a hook in a form we do not know")?;
                    self.add_hook_handler(kind, handler, file)?;
                }
            }
        }
        Ok(())
    }

    /// A hook handler of Claude or Codex.
    fn add_hook_handler(
        &mut self,
        kind: StartupKind,
        handler: &Map<String, Value>,
        file: &str,
    ) -> Result<(), PluginError> {
        match handler.get("type").and_then(Value::as_str) {
            Some("command") => {
                let command = required_text(handler, "command", file)?;
                self.add_command(kind, command, file);
            }
            Some("mcp_tool") => self.add(kind, StartedAction::McpTool, file),
            Some("prompt" | "agent") => {
                self.add(kind, StartedAction::ModelCall, file);
            }
            Some("http") if self.program == PluginProgram::Claude => {
                self.add(kind, StartedAction::WebRequest, file);
            }
            _ => return Err(unknown_form(file, "has a hook of a type we do not know")),
        }
        Ok(())
    }
}

fn object<'a>(
    value: &'a Value,
    file: &str,
    form: &str,
) -> Result<&'a Map<String, Value>, PluginError> {
    value.as_object().ok_or_else(|| unknown_form(file, form))
}

fn list<'a>(value: &'a Value, file: &str, form: &str) -> Result<&'a [Value], PluginError> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| unknown_form(file, form))
}

fn required_text<'a>(
    fields: &'a Map<String, Value>,
    name: &str,
    file: &str,
) -> Result<&'a str, PluginError> {
    fields
        .get(name)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| unknown_form(file, &format!("has an entry without a usable {name}")))
}

/// Server lists come with or without the outer `mcpServers`.
fn named_servers<'a>(
    fields: &'a Map<String, Value>,
    file: &str,
) -> Result<&'a Map<String, Value>, PluginError> {
    match fields.get("mcpServers") {
        Some(servers) => object(servers, file, "has MCP servers in a form we do not know"),
        None => Ok(fields),
    }
}

#[cfg(test)]
#[path = "startup_declarations_test.rs"]
mod tests;
