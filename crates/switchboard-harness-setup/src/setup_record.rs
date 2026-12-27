//! What the Router put into the person's settings, written down in the Router's own folder.

use crate::owner_file::{self, ChangeLog, FileProblem, Trace};
use serde::{Deserialize, Serialize};
use serde_json::Value;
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
    /// The whole text of a file that is ours alone. With any other text it is the person's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    /// Each server that was not there, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub servers: BTreeMap<String, AddedServer>,
    /// Each server of the person's that got a new address, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub corrected: BTreeMap<String, Corrected>,
    /// Objects and lists that were not there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opened: Vec<Vec<String>>,
    /// Lists and objects that were there and empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filled: Vec<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddedServer {
    /// The address that we wrote. With another one the server is the person's.
    pub url: String,
    /// Its text, where the file is TOML.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Corrected {
    /// The address that the person had.
    pub from: String,
    /// The one that we wrote.
    pub to: String,
}

impl Added {
    /// Forgets each server that has not the address any more that we wrote. `url_of` tells the
    /// one that stands under a name now.
    pub fn forget_changed_servers<'a>(&mut self, url_of: impl Fn(&str) -> Option<&'a str>) {
        self.servers
            .retain(|name, server| url_of(name) == Some(server.url.as_str()));
        self.corrected
            .retain(|name, address| url_of(name) == Some(address.to.as_str()));
    }

    /// A server got the address `to`: one of ours, or one of the person's.
    pub fn note_address(&mut self, name: &str, from: &str, to: &str) {
        if let Some(server) = self.servers.get_mut(name) {
            to.clone_into(&mut server.url);
            return;
        }
        let from = self
            .corrected
            .remove(name)
            .map_or_else(|| from.to_owned(), |corrected| corrected.from);
        if from != to {
            let to = to.to_owned();
            self.corrected
                .insert(name.to_owned(), Corrected { from, to });
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "file", content = "text")]
pub enum Emptiness {
    Missing,
    Blank(String),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Pending {
    added: Added,
    trace: Trace,
}

/// One server of Claude on its way from one entry to another. Claude makes the change itself,
/// in two steps where an entry is replaced, and either can fail.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerSwap {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Stored {
    version: u32,
    enabled: bool,
    #[serde(default)]
    files: BTreeMap<SettingsFile, Added>,
    /// What a file gets next. Until its trace says that it came, `files` counts.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pending: BTreeMap<SettingsFile, Pending>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    swaps: BTreeMap<String, ServerSwap>,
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

impl Stored {
    fn set(&mut self, file: SettingsFile, added: &Added) {
        if *added == Added::default() {
            self.files.remove(&file);
        } else {
            self.files.insert(file, added.clone());
        }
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
            pending: BTreeMap::new(),
            swaps: BTreeMap::new(),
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
        let mut record = Self {
            root: root.to_owned(),
            stored: stored(root)?,
            _lock: lock,
        };
        record
            .settle_pending()
            .map_err(|problem| RecordError::Unusable(problem.to_string()))?;
        Ok(record)
    }

    /// An earlier setup ended between two steps. Each file tells whether its change came.
    fn settle_pending(&mut self) -> Result<(), FileProblem> {
        for (file, pending) in self.stored.pending.clone() {
            let is_made = pending.trace.is_made()?;
            self.save(|stored| {
                stored.pending.remove(&file);
                if is_made {
                    stored.set(file, &pending.added);
                }
            })?;
            pending.trace.clear()?;
        }
        Ok(())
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
        self.save(|stored| stored.set(file, added))
    }

    /// What writes down each change of `file`, which is at `path`.
    pub fn log_of<'a>(&'a mut self, file: SettingsFile, path: &'a Path) -> FileLog<'a> {
        FileLog {
            record: self,
            file,
            path,
        }
    }

    pub fn swaps(&self) -> BTreeMap<String, ServerSwap> {
        self.stored.swaps.clone()
    }

    pub fn begin_swap(&mut self, name: &str, swap: &ServerSwap) -> Result<(), FileProblem> {
        self.save(|stored| {
            stored.swaps.insert(name.to_owned(), swap.clone());
        })
    }

    /// The swap is over. With `added` it was made, and that is ours now.
    pub fn end_swap(&mut self, name: &str, added: Option<&Added>) -> Result<(), FileProblem> {
        self.save(|stored| {
            stored.swaps.remove(name);
            if let Some(added) = added {
                stored.set(SettingsFile::ClaudeServers, added);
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
        owner_file::write(&self.root.join(RECORD), &text)?;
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
        owner_file::write(&copy, &text)
    }
}

pub struct FileLog<'a> {
    record: &'a mut SetupRecord,
    file: SettingsFile,
    path: &'a Path,
}

impl ChangeLog<Added> for FileLog<'_> {
    fn intend(&mut self, made: &Added, trace: &Trace) -> Result<(), FileProblem> {
        self.record.keep_first_copy(self.file, self.path)?;
        let pending = Pending {
            added: made.clone(),
            trace: trace.clone(),
        };
        self.record.save(|stored| {
            stored.pending.insert(self.file, pending);
        })
    }

    fn settle(&mut self, made: Option<&Added>) -> Result<(), FileProblem> {
        self.record.save(|stored| {
            stored.pending.remove(&self.file);
            if let Some(added) = made {
                stored.set(self.file, added);
            }
        })
    }
}

#[cfg(test)]
#[path = "setup_record_test.rs"]
mod tests;
