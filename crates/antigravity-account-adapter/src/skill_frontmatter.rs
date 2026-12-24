//! Antigravity publishes the YAML name, independent of the skill's directory.
use switchboard_account_contracts::WorkspaceSkillSpec;
use workspace_ids::WorkspaceId;

pub(crate) fn rewrite_skill_names(workspace: &WorkspaceId, skills: &mut [WorkspaceSkillSpec]) {
    for skill in skills {
        let name = format!("switchboard-{workspace}-{}", skill.name);
        for file in &mut skill.relative_files {
            if file.path == "SKILL.md" {
                file.content = with_projected_name(&file.content, &name);
            }
        }
    }
}

/// Preserve the rest of the header and Markdown verbatim, including nested
/// metadata named "name". Validated skill names are safe YAML plain scalars.
fn with_projected_name(markdown: &str, name: &str) -> String {
    let newline = if markdown.starts_with("---\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines = markdown.split_inclusive('\n');
    if lines.next().is_some_and(|first| first.trim_end() == "---") {
        let mut output = format!("---{newline}name: {name}{newline}");
        let mut replacing_name = false;
        while let Some(line) = lines.next() {
            if matches!(line.trim_end(), "---" | "...") {
                output.push_str(line);
                output.extend(lines);
                return output;
            }
            if !line.starts_with(char::is_whitespace) {
                replacing_name = line.split_once(':').is_some_and(|(key, _)| {
                    matches!(key.trim_end(), "name" | "'name'" | "\"name\"")
                });
            }
            if !replacing_name {
                output.push_str(line);
            }
        }
    }
    // A document with no complete header (including a leading horizontal
    // rule) is all body. Give it a name without consuming any Markdown.
    format!("---{newline}name: {name}{newline}---{newline}{markdown}")
}

#[cfg(test)]
#[path = "skill_frontmatter_test.rs"]
mod tests;
