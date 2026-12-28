//! Where each program looks for the person's skills.
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentProgram {
    Claude,
    Codex,
    Antigravity,
    Cursor,
}

impl AgentProgram {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::Antigravity, Self::Cursor];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Cursor => "Cursor",
        }
    }

    /// Below the home of the person. `CODEX_HOME` and `CLAUDE_CONFIG_DIR` are not followed: in
    /// a session of a managed account they lead into that account's folder.
    const fn skills_below_home(self) -> &'static str {
        match self {
            Self::Claude => ".claude/skills",
            Self::Codex => ".codex/skills",
            Self::Antigravity => ".gemini/config/skills",
            Self::Cursor => ".cursor/skills",
        }
    }

    pub(crate) fn skills_folder(self, home: &Path) -> PathBuf {
        home.join(self.skills_below_home())
    }

    /// A program without its own folder was never used here. It gets none from us.
    pub(crate) fn is_used(self, home: &Path) -> bool {
        home.join(match self {
            Self::Claude => ".claude",
            Self::Codex => ".codex",
            Self::Antigravity => ".gemini/antigravity-cli",
            Self::Cursor => ".cursor",
        })
        .is_dir()
    }
}
