//! The folders where agents keep their installed skills and plugins: a
//! session started in auto may read them without asking, and never write
//! them (D1 R18 read side). Each agent reads its own instructions from
//! these folders on its first turn, so a session that had to ask for them
//! could not start its work.

use std::path::{Path, PathBuf};

/// Skill and plugin folders under the owner's home, one per agent harness
/// install layout: Claude Code's plugins and skills, the shared agent
/// skills, and Antigravity's configured and built-in skills.
const SKILL_FOLDERS_UNDER_HOME: &[&str] = &[
    ".claude/plugins",
    ".claude/skills",
    ".agents/skills",
    ".gemini/config/plugins",
    ".gemini/config/skills",
    ".gemini/antigravity-cli/builtin/skills",
];

/// The agent skill folders under `home` that exist as folders, resolved
/// through symlinks, once each. A folder absent on this computer is left
/// out; an empty `home` names none.
#[must_use]
pub fn agent_skill_read_only_roots(home: &Path) -> Vec<PathBuf> {
    if home.as_os_str().is_empty() || !home.is_absolute() {
        return Vec::new();
    }
    let mut roots = Vec::new();
    for folder in SKILL_FOLDERS_UNDER_HOME {
        let Ok(resolved) = std::fs::canonicalize(home.join(folder)) else {
            continue;
        };
        if resolved.is_dir() && !roots.contains(&resolved) {
            roots.push(resolved);
        }
    }
    roots
}

#[cfg(test)]
#[path = "agent_skill_roots_test.rs"]
mod tests;
