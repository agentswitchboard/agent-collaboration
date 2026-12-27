//! The texts, as they are in `agent-skills/`.

/// One folder of `agent-skills/`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Skill {
    pub name: &'static str,
    pub files: &'static [SkillFile],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SkillFile {
    /// Below the skill's folder, with `/` between the parts.
    pub path: &'static str,
    pub text: &'static str,
}

/// Every skill of this version. Each file of `agent-skills/` has its line here; a test tells who
/// forgot one.
pub const SKILLS: &[Skill] = &[Skill {
    name: "agent-collaboration",
    files: &[
        SkillFile {
            path: "SKILL.md",
            text: include_str!("../../../agent-skills/agent-collaboration/SKILL.md"),
        },
        SkillFile {
            path: "references/mcp-usage.md",
            text: include_str!("../../../agent-skills/agent-collaboration/references/mcp-usage.md"),
        },
    ],
}];

/// The names of skills that an earlier version had. They are taken out where they are ours.
pub(crate) const DROPPED: &[&str] = &[];

impl Skill {
    /// The skill itself, or the reference with this name: `mcp-usage` or its path.
    #[must_use]
    pub fn text_of(&self, reference: Option<&str>) -> Option<&'static str> {
        let wanted = match reference {
            None => "SKILL.md".to_owned(),
            Some(path) if path.contains('/') => path.to_owned(),
            Some(name) => format!("references/{}.md", name.trim_end_matches(".md")),
        };
        self.files
            .iter()
            .find(|file| file.path == wanted)
            .map(|file| file.text)
    }

    /// The names that [`Skill::text_of`] knows.
    pub fn references(&self) -> impl Iterator<Item = &'static str> {
        self.files.iter().filter_map(|file| {
            file.path
                .strip_prefix("references/")?
                .strip_suffix(".md")
                .filter(|name| !name.contains('/'))
        })
    }
}

#[cfg(test)]
#[path = "skill_texts_test.rs"]
mod tests;
