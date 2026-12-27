//! Whether the person wants the skills. It stands in the Router's own folder and stays after
//! an update.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt as _,
    path::Path,
};

const SWITCH: &str = "agent-skill.json";
const LOCK: &str = "agent-skill.lock";
const VERSION: u32 = 1;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Stored {
    version: u32,
    enabled: bool,
}

/// Nothing was changed.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SwitchProblem {
    #[error("another setup of the skills is running; try again")]
    Busy,
    #[error("the Router's folder cannot be used: {0}")]
    Io(String),
    #[error(
        "agent-skill.json in the Router's folder cannot be read, so it is not known whether you want the skills"
    )]
    Unreadable,
}

impl From<io::Error> for SwitchProblem {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind().to_string())
    }
}

/// The skills are on until the person turns them off.
///
/// # Errors
/// The file is there and does not say it.
pub fn is_enabled(router_root: &Path) -> Result<bool, SwitchProblem> {
    let text = match fs::read_to_string(router_root.join(SWITCH)) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(_) => return Err(SwitchProblem::Unreadable),
    };
    match serde_json::from_str(&text) {
        Ok(Stored {
            version: VERSION,
            enabled,
        }) => Ok(enabled),
        Ok(_) | Err(_) => Err(SwitchProblem::Unreadable),
    }
}

/// Held by the one setup that runs.
pub struct Switch<'a> {
    router_root: &'a Path,
    enabled: bool,
    _lock: File,
}

impl<'a> Switch<'a> {
    pub fn hold(router_root: &'a Path) -> Result<Self, SwitchProblem> {
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(router_root.join(LOCK))?;
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| SwitchProblem::Busy)?;
        Ok(Self {
            router_root,
            enabled: is_enabled(router_root)?,
            _lock: lock,
        })
    }

    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set(&mut self, enabled: bool) -> Result<(), SwitchProblem> {
        if self.enabled != enabled {
            let stored = Stored {
                version: VERSION,
                enabled,
            };
            let text = serde_json::to_string(&stored).map_err(|_| SwitchProblem::Unreadable)?;
            let next = self.router_root.join(format!(".{SWITCH}.next"));
            fs::write(&next, text + "\n")?;
            fs::rename(next, self.router_root.join(SWITCH))?;
            self.enabled = enabled;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "switch_test.rs"]
mod tests;
