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
}
