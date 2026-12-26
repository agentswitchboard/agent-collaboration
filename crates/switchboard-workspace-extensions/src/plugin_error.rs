//! Why a plugin, or a whole Sync, could not be used.

/// The codes a program's projection row carries, in the order that decides which one
/// it names when several apply.
#[derive(
    Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum PluginFailureCode {
    PluginStorageFull,
    PluginSourceUnreadable,
    PluginInvalid,
    PluginUnusable,
    PluginConflict,
    PluginNeedsSync,
}

impl PluginFailureCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PluginStorageFull => "plugin_storage_full",
            Self::PluginSourceUnreadable => "plugin_source_unreadable",
            Self::PluginInvalid => "plugin_invalid",
            Self::PluginUnusable => "plugin_unusable",
            Self::PluginConflict => "plugin_conflict",
            Self::PluginNeedsSync => "plugin_needs_sync",
        }
    }
}

/// How a confirmation differs from what this Mac has prepared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfirmationMismatch {
    NothingPrepared,
    Files,
    Plugins,
    Programs,
}

impl std::fmt::Display for ConfirmationMismatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NothingPrepared => "nothing is prepared for this workspace",
            Self::Files => "the prepared files are not the confirmed ones",
            Self::Plugins => "a confirmed plugin is not one that can be chosen",
            Self::Programs => "the confirmed programs are not the ones shown",
        })
    }
}

/// The messages name sizes and files. They never repeat a command's arguments.
#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error(
        "the plugin folders of this Mac use {used} bytes and this update needs {needed} more, \
         over the limit of {limit} bytes; restarting this Mac frees {freed_by_restart} bytes"
    )]
    StorageFull {
        used: u64,
        needed: u64,
        limit: u64,
        freed_by_restart: u64,
    },
    #[error("the repository, commit or folder is not readable: {0}")]
    SourceUnreadable(&'static str),
    #[error("{0}")]
    Invalid(String),
    #[error("no program of this Mac can load the plugin")]
    Unusable,
    #[error("the account has its own plugin of the same name")]
    Conflict,
    #[error("the program refuses a hook it had accepted; it needs a new Sync")]
    NeedsSync,
    #[error("the confirmation is refused: {0}")]
    ConfirmationRefused(ConfirmationMismatch),
    #[error("the download was cancelled")]
    Cancelled,
    /// A local record or folder that this crate wrote and can no longer trust.
    #[error("the local plugin record of the workspace is damaged")]
    DamagedRecord,
    #[error("plugin file operation failed")]
    Io(#[from] std::io::Error),
}

impl PluginError {
    /// The code to report, for the failures that a person can act on.
    #[must_use]
    pub const fn code(&self) -> Option<PluginFailureCode> {
        match self {
            Self::StorageFull { .. } => Some(PluginFailureCode::PluginStorageFull),
            Self::SourceUnreadable(_) => Some(PluginFailureCode::PluginSourceUnreadable),
            Self::Invalid(_) => Some(PluginFailureCode::PluginInvalid),
            Self::Unusable => Some(PluginFailureCode::PluginUnusable),
            Self::Conflict => Some(PluginFailureCode::PluginConflict),
            Self::NeedsSync => Some(PluginFailureCode::PluginNeedsSync),
            Self::ConfirmationRefused(_) | Self::Cancelled | Self::DamagedRecord | Self::Io(_) => {
                None
            }
        }
    }

    pub(crate) fn invalid(reason: impl Into<String>) -> Self {
        Self::Invalid(reason.into())
    }
}

impl From<rustix::io::Errno> for PluginError {
    fn from(error: rustix::io::Errno) -> Self {
        Self::Io(error.into())
    }
}
