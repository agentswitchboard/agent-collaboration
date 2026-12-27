//! What the Router put into the person's settings, written down in the Router's own folder.

use crate::owner_file::{self, FileProblem};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
};

const RECORD: &str = "harness-setup.json";
const LOCK: &str = "harness-setup.lock";
/// Where each settings file is kept as it was before the Router first changed it.
const COPIES: &str = "harness-setup-before";
const VERSION: u32 = 1;

/// One settings file that the Router changes.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SettingsFile {
    ClaudeServers,
    ClaudeRules,
    CodexServers,
    CodexRules,
    AntigravityServers,
    AntigravityRules,
}

impl SettingsFile {
    const fn copy_name(self) -> &'static str {
        match self {
            Self::ClaudeServers => "claude.json",
            Self::ClaudeRules => "claude-settings.json",
            Self::CodexServers => "codex-config.toml",
            Self::CodexRules => "codex-switchboard.rules",
            Self::AntigravityServers => "antigravity-mcp_config.json",
            Self::AntigravityRules => "antigravity-settings.json",
        }
    }
}

/// Exactly what of a settings file is ours.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Added {
    /// What the file said when it was missing (`None`) or had nothing in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Emptiness>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    /// Each server by name, with its text where the file is TOML.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub servers: BTreeMap<String, String>,
    /// The earlier address of a server that the person had, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub corrected: BTreeMap<String, String>,
    /// Objects and lists that were not there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opened: Vec<Vec<String>>,
    /// Lists and objects that were there and empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filled: Vec<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "file", content = "text")]
pub enum Emptiness {
    Missing,
    Blank(String),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Stored {
    version: u32,
    enabled: bool,
    #[serde(default)]
    files: BTreeMap<SettingsFile, Added>,
}

#[derive(Debug, thiserror::Error)]
pub enum RecordError {
    #[error("another setup is running; try again")]
    Busy,
    #[error("the record of what the Router added cannot be used, so nothing is changed: {0}")]
    Unusable(String),
}

impl From<io::Error> for RecordError {
    fn from(error: io::Error) -> Self {
        Self::Unusable(error.kind().to_string())
    }
}

/// The record, held by the one setup that runs.
pub struct SetupRecord {
    root: PathBuf,
    stored: Stored,
    _lock: File,
}

fn stored(root: &Path) -> Result<Stored, RecordError> {
    let unusable = |problem: FileProblem| RecordError::Unusable(problem.to_string());
    let Some(text) = owner_file::read(&root.join(RECORD)).map_err(unusable)? else {
        return Ok(Stored {
            version: VERSION,
            enabled: true,
            files: BTreeMap::new(),
        });
    };
    let stored: Stored =
        serde_json::from_str(&text).map_err(|_| unusable(FileProblem::UnknownForm))?;
    if stored.version != VERSION {
        return Err(RecordError::Unusable("a newer Router wrote it".to_owned()));
    }
    Ok(stored)
}

/// Whether the setup is on. It is until the person turns it off.
pub fn is_enabled(root: &Path) -> Result<bool, RecordError> {
    stored(root).map(|stored| stored.enabled)
}

impl SetupRecord {
    pub fn open(root: &Path) -> Result<Self, RecordError> {
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(root.join(LOCK))?;
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| RecordError::Busy)?;
        Ok(Self {
            root: root.to_owned(),
            stored: stored(root)?,
            _lock: lock,
        })
    }

    pub const fn is_enabled(&self) -> bool {
        self.stored.enabled
    }

    pub fn added(&self, file: SettingsFile) -> Added {
        self.stored.files.get(&file).cloned().unwrap_or_default()
    }

    pub fn set_enabled(&mut self, enabled: bool) -> Result<(), FileProblem> {
        self.save(|stored| stored.enabled = enabled)
    }

    pub fn set_added(&mut self, file: SettingsFile, added: &Added) -> Result<(), FileProblem> {
        self.save(|stored| {
            if *added == Added::default() {
                stored.files.remove(&file);
            } else {
                stored.files.insert(file, added.clone());
            }
        })
    }

    fn save(&mut self, change: impl FnOnce(&mut Stored)) -> Result<(), FileProblem> {
        let mut next = self.stored.clone();
        change(&mut next);
        if next == self.stored {
            return Ok(());
        }
        let mut text = serde_json::to_string_pretty(&next).map_err(|_| FileProblem::UnknownForm)?;
        text.push('\n');
        owner_file::change(
            &self.root.join(RECORD),
            |_| Ok((Some(text.clone()), ())),
            |()| Ok(()),
        )?;
        self.stored = next;
        Ok(())
    }

    /// Keeps the file as it is now, the first time that the Router changes it.
    pub fn keep_first_copy(&self, file: SettingsFile, path: &Path) -> Result<(), FileProblem> {
        let folder = self.root.join(COPIES);
        let copy = folder.join(file.copy_name());
        if fs::symlink_metadata(&copy).is_ok() {
            return Ok(());
        }
        let Some(text) = owner_file::read(path)? else {
            return Ok(());
        };
        match fs::DirBuilder::new().mode(0o700).create(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        owner_file::change(&copy, |_| Ok((Some(text.clone()), ())), |()| Ok(()))
    }
}

#[cfg(test)]
#[path = "setup_record_test.rs"]
mod tests;
