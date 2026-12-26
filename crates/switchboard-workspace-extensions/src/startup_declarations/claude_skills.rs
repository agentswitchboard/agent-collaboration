//! Commands inside a skill or a command file of Claude Code. They run when the text is
//! used, without Claude choosing them: hooks from the front matter, and commands whose
//! output becomes part of the text.
//!
//! Agent files are not read here. For a plugin's agent Claude ignores `hooks` and
//! `mcpServers`, and it does not run commands in the text.
use super::{
    DeclaredFiles, StartupKind, Startups, declared_files::manifest_path, object, unknown_form,
    yaml_key::values_of_key,
};
use crate::PluginError;
use serde_json::{Map, Value};

const SKILL: &str = "SKILL.md";
const COMMANDS: &str = "commands";

pub(super) fn read(
    files: &DeclaredFiles<'_>,
    manifest: &Map<String, Value>,
    manifest_file: &str,
    found: &mut Startups,
) -> Result<(), PluginError> {
    // The manifest can name any folder for skills, so each `SKILL.md` counts.
    for folder in files.folders()? {
        let path = DeclaredFiles::below(&folder, SKILL);
        if files.exists(&path)? {
            text_file(files, &path, found)?;
        }
    }
    let mut commands = files.markdown_at(COMMANDS)?;
    match manifest.get("commands") {
        None => {}
        Some(Value::Object(named)) => {
            for command in named.values() {
                let command = object(command, manifest_file, "has a command we do not know")?;
                match (command.get("source"), command.get("content")) {
                    (Some(Value::String(path)), None) => {
                        commands.extend(named_files(files, path, manifest_file)?);
                    }
                    (None, Some(Value::String(content))) => {
                        text(content, manifest_file, found)?;
                    }
                    _ => return Err(unknown_form(manifest_file, "has a command we do not know")),
                }
            }
        }
        Some(declared) => {
            let entries = match declared {
                Value::Array(entries) => entries.as_slice(),
                entry @ (Value::Null
                | Value::Bool(_)
                | Value::Number(_)
                | Value::String(_)
                | Value::Object(_)) => std::slice::from_ref(entry),
            };
            for entry in entries {
                let path = entry
                    .as_str()
                    .ok_or_else(|| unknown_form(manifest_file, "has commands we do not know"))?;
                commands.extend(named_files(files, path, manifest_file)?);
            }
        }
    }
    commands.sort_unstable();
    commands.dedup();
    for path in commands {
        // A skill below a commands folder was read with the skills.
        if !path
            .rsplit('/')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(SKILL))
        {
            text_file(files, &path, found)?;
        }
    }
    Ok(())
}

/// A file, or a folder of them. `./` is the plugin itself.
fn named_files(
    files: &DeclaredFiles<'_>,
    path: &str,
    manifest_file: &str,
) -> Result<Vec<String>, PluginError> {
    if matches!(path, "." | "./") {
        return files.markdown_at("");
    }
    let path = manifest_path(path.trim_end_matches('/'), manifest_file)?;
    if !files.exists(path)? {
        return Err(unknown_form(path, "is named by the manifest but missing"));
    }
    files.markdown_at(path)
}

fn text_file(
    files: &DeclaredFiles<'_>,
    path: &str,
    found: &mut Startups,
) -> Result<(), PluginError> {
    text(&files.read_text(path)?, path, found)
}

fn text(text: &str, file: &str, found: &mut Startups) -> Result<(), PluginError> {
    if let Some(front) = front_matter(text) {
        let hooks = values_of_key(front, "hooks")
            .map_err(|_| unknown_form(file, "has front matter with hooks that we cannot read"))?;
        for events in hooks {
            if !events.is_null() {
                let events = object(&events, file, "has hooks in a form we do not know")?;
                found.add_hook_events(StartupKind::SkillHook, events, file)?;
            }
        }
    }
    // Where the front matter ends is Claude's business. A command above it is listed too.
    for command in injected_commands(text) {
        found.add_command(StartupKind::SkillCommand, command, file);
    }
    Ok(())
}

/// Whether Claude lists a skill as a command. It leaves one out only for
/// `user-invocable: false`. A mark in a form that is not read here hides nothing.
pub fn claude_lists_skill(entry_document: &str) -> bool {
    let marks = front_matter(entry_document)
        .and_then(|front| values_of_key(front, "user-invocable").ok())
        .unwrap_or_default();
    !marks.last().is_some_and(|mark| {
        mark.as_str()
            .is_some_and(|mark| mark.eq_ignore_ascii_case("false"))
    })
}

/// Claude's pattern is `^---\s*\n([\s\S]*?)---\s*\n?`. It ends at the first `---`, also
/// inside a line. The first line that starts with `---` can only give more text.
fn front_matter(text: &str) -> Option<&str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let after = text.strip_prefix("---")?;
    let start = after.find(|c: char| !c.is_whitespace())?;
    if !after.get(..start)?.contains(['\n', '\r']) {
        return None;
    }
    // Keep the first line's own indentation.
    let start = after.get(..start)?.rfind(['\n', '\r'])? + 1;
    let body = after.get(start..)?;
    let line_end = body
        .match_indices("---")
        .map(|(index, _)| index)
        .find(|index| {
            *index == 0
                || body
                    .get(..*index)
                    .is_some_and(|before| before.ends_with(['\n', '\r']))
        });
    body.get(..line_end.or_else(|| body.find("---"))?)
}

/// `` (?<=^|\s)!`([^`]+)` `` and ```` ```!\s*\n?([\s\S]*?)\n?``` ````, at every place where
/// one can start.
fn injected_commands(text: &str) -> impl Iterator<Item = &str> {
    let inline = text.match_indices("!`").filter_map(|(index, mark)| {
        let before = text.get(..index)?.chars().next_back();
        before
            .is_none_or(|c| c.is_whitespace() || c == '\u{feff}')
            .then_some(())?;
        between(text, index + mark.len(), "`")
    });
    let fenced = text
        .match_indices("```!")
        .filter_map(|(index, mark)| between(text, index + mark.len(), "```"));
    inline
        .chain(fenced)
        .filter(|command| !command.trim().is_empty())
}

fn between<'a>(text: &'a str, start: usize, end: &str) -> Option<&'a str> {
    Some(text.get(start..)?.split_once(end)?.0)
}

#[cfg(test)]
#[path = "claude_skills_test.rs"]
mod tests;
