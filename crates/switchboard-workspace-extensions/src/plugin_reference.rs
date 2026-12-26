//! A plugin as the workspace names it: one folder of one exact commit.
use crate::PluginError;
use serde::{Deserialize, Serialize};

const MAX_NAME_LENGTH: usize = 64;
const MAX_FOLDER_LENGTH: usize = 512;
const COMMIT_ID_LENGTH: usize = 40;

/// The workspace's own skills are published under this name.
const WORKSPACE_SKILLS_PLUGIN: &str = "switchboard";

macro_rules! checked_text {
    ($(#[$documentation:meta])* $name:ident, $check:expr, $reason:literal) => {
        $(#[$documentation])*
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, PluginError> {
                let value = value.into();
                let check: fn(&str) -> bool = $check;
                if check(&value) {
                    Ok(Self(value))
                } else {
                    Err(PluginError::invalid($reason))
                }
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = PluginError;
            fn try_from(value: String) -> Result<Self, PluginError> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

checked_text!(
    /// Also a folder name on disk. Lower case only, so two names never share a folder on a Mac.
    PluginName,
    |name| {
        name.len() <= MAX_NAME_LENGTH
            && name != WORKSPACE_SKILLS_PLUGIN
            && !name.contains("..")
            && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && name.ends_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && name
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.'))
    },
    "a plugin name has at most 64 lower-case letters, digits, dots, hyphens and underscores, \
     and is not \"switchboard\""
);

checked_text!(
    GitHubOwner,
    |owner| {
        (1..=100).contains(&owner.len())
            && owner.starts_with(|c: char| c.is_ascii_alphanumeric())
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    },
    "not a GitHub owner"
);

checked_text!(
    GitHubRepository,
    |repository| {
        (1..=100).contains(&repository.len())
            && !matches!(repository, "." | "..")
            && repository
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    },
    "not a GitHub repository name"
);

checked_text!(
    /// A full commit id. A branch, a tag or a short id could mean other files tomorrow.
    CommitId,
    |commit| {
        commit.len() == COMMIT_ID_LENGTH
            && commit.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    },
    "the version must be a full commit id of 40 lower-case hexadecimal digits"
);

checked_text!(
    /// Relative to the repository's root. The empty folder is the root itself.
    PluginFolder,
    |folder| {
        folder.is_empty()
            || folder.len() <= MAX_FOLDER_LENGTH && folder.split('/').all(is_plain_file_name)
    },
    "the folder must be a relative path without \"..\""
);

impl PluginFolder {
    pub(crate) fn components(&self) -> impl Iterator<Item = &str> {
        self.0.split('/').filter(|component| !component.is_empty())
    }
}

/// One name inside a folder: no separator, nothing that leads elsewhere, and not Git's own.
pub(crate) fn is_plain_file_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.eq_ignore_ascii_case(".git")
        && !name
            .chars()
            .any(|c| matches!(c, '/' | '\\') || c.is_control())
}

/// Two plugins of one commit share its download.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GitHubCommit {
    pub owner: GitHubOwner,
    pub repository: GitHubRepository,
    pub commit: CommitId,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", deny_unknown_fields, rename_all = "camelCase")]
pub enum PluginSource {
    GitHub {
        commit: GitHubCommit,
        folder: PluginFolder,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PluginReference {
    pub name: PluginName,
    pub source: PluginSource,
}

/// The programs that can load a plugin.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginProgram {
    Claude,
    Codex,
    Antigravity,
}

impl PluginProgram {
    pub(crate) const fn folder_name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
        }
    }

    /// The manifest that makes a plugin one for this program. No format is translated.
    pub(crate) const fn manifest_path(self) -> &'static str {
        match self {
            Self::Claude => ".claude-plugin/plugin.json",
            Self::Codex => ".codex-plugin/plugin.json",
            Self::Antigravity => "plugin.json",
        }
    }
}

#[cfg(test)]
#[path = "plugin_reference_test.rs"]
mod tests;
