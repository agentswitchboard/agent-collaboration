//! Where a person's programs keep their settings, and which of the programs they use.

use crate::setup_record::SettingsFile;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HarnessProgram {
    Claude,
    Codex,
    Antigravity,
}

impl HarnessProgram {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::Antigravity];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
        }
    }

    pub(crate) const fn servers_file(self) -> SettingsFile {
        match self {
            Self::Claude => SettingsFile::ClaudeServers,
            Self::Codex => SettingsFile::CodexServers,
            Self::Antigravity => SettingsFile::AntigravityServers,
        }
    }

    pub(crate) const fn rules_file(self) -> SettingsFile {
        match self {
            Self::Claude => SettingsFile::ClaudeRules,
            Self::Codex => SettingsFile::CodexRules,
            Self::Antigravity => SettingsFile::AntigravityRules,
        }
    }
}

/// The settings below one home folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PersonalSettings {
    home: PathBuf,
    codex_home: PathBuf,
}

impl PersonalSettings {
    #[must_use]
    pub fn in_home(home: PathBuf) -> Self {
        Self {
            codex_home: home.join(".codex"),
            home,
        }
    }

    /// Codex can keep its settings elsewhere.
    #[must_use]
    pub fn with_codex_home(mut self, codex_home: PathBuf) -> Self {
        self.codex_home = codex_home;
        self
    }

    #[must_use]
    pub fn home(&self) -> &Path {
        &self.home
    }

    #[must_use]
    pub fn codex_home(&self) -> &Path {
        &self.codex_home
    }

    /// A program without a folder of its own was never used here. It gets none from us.
    #[must_use]
    pub fn uses(&self, program: HarnessProgram) -> bool {
        match program {
            HarnessProgram::Claude => self.home.join(".claude"),
            HarnessProgram::Codex => self.codex_home.clone(),
            HarnessProgram::Antigravity => self.home.join(".gemini/antigravity-cli"),
        }
        .is_dir()
    }

    pub(crate) fn path(&self, file: SettingsFile) -> PathBuf {
        let below = match file {
            SettingsFile::ClaudeServers => ".claude.json",
            SettingsFile::ClaudeRules => ".claude/settings.json",
            SettingsFile::CodexServers => return self.codex_home.join("config.toml"),
            SettingsFile::CodexRules => {
                return self
                    .codex_home
                    .join("rules")
                    .join(switchboard_harness_baseline::CODEX_RULES_FILE);
            }
            SettingsFile::AntigravityServers => ".gemini/config/mcp_config.json",
            SettingsFile::AntigravityRules => ".gemini/antigravity-cli/settings.json",
        };
        self.home.join(below)
    }

    pub(crate) fn codex_rule_files(&self) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(self.codex_home.join("rules")) else {
            return Vec::new();
        };
        let mut files: Vec<_> = entries
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.extension().is_some_and(|name| name == "rules") && path.is_file())
            .collect();
        files.sort();
        files
    }

    /// The path as a person knows it.
    pub(crate) fn shown(&self, path: &Path) -> String {
        path.strip_prefix(&self.home).map_or_else(
            |_| path.display().to_string(),
            |below| format!("~/{}", below.display()),
        )
    }
}
