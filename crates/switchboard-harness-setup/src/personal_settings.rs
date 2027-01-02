//! Where a person's programs keep their settings.

use std::path::{Path, PathBuf};

/// The settings below one home folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PersonalSettings {
    home: PathBuf,
}

impl PersonalSettings {
    #[must_use]
    pub fn in_home(home: PathBuf) -> Self {
        Self { home }
    }

    #[must_use]
    pub fn home(&self) -> &Path {
        &self.home
    }

    pub(crate) fn claude_servers(&self) -> PathBuf {
        self.home.join(".claude.json")
    }

    pub(crate) fn claude_permissions(&self) -> PathBuf {
        self.home.join(".claude/settings.json")
    }
    pub(crate) fn codex_config(&self) -> PathBuf {
        self.home.join(".codex/config.toml")
    }
    pub(crate) fn antigravity_servers(&self) -> PathBuf {
        self.home.join(".gemini/config/mcp_config.json")
    }
    pub(crate) fn antigravity_permissions(&self) -> PathBuf {
        self.home.join(".gemini/antigravity-cli/settings.json")
    }
}
