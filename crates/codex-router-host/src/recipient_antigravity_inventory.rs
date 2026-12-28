//! Read-only custody evidence for interactive Antigravity CLI (`agy`) conversations.
//!
//! Interactive `agy` stores one `<uuid>.db` file per conversation under
//! `$HOME/.gemini/antigravity-cli/conversations/`. Checking file existence after
//! strict UUID validation admits interactive `agy` sessions in O(1) without
//! opening SQLite or allowing path traversal.

use crate::recipient_inventory_readability::InventoryReadabilityLog;
use std::{io, path::PathBuf};
use switchboard_message_custody::recipient_sessions::{
    InventoryRead, SessionId, SessionInventory, SessionInventoryAnswer, SessionInventoryPart,
    SessionInventorySource,
};

const UNAVAILABLE: SessionInventoryAnswer = SessionInventoryAnswer::AtLeast(0);

/// Resolves interactive Antigravity CLI conversation IDs from `<dir>/<uuid>.db`.
pub struct AntigravityCliSessionInventory {
    conversations_directory: PathBuf,
    readability: InventoryReadabilityLog,
}

impl AntigravityCliSessionInventory {
    #[must_use]
    pub fn new(conversations_directory: PathBuf) -> Self {
        Self {
            conversations_directory,
            readability: InventoryReadabilityLog::new("antigravity_cli"),
        }
    }

    async fn lookup(&self, session_id: &SessionId) -> SessionInventoryAnswer {
        let Ok(parsed) = uuid::Uuid::parse_str(session_id.as_str()) else {
            return SessionInventoryAnswer::Complete(0);
        };
        let canonical = parsed.hyphenated().to_string();
        if canonical != session_id.as_str() {
            return SessionInventoryAnswer::Complete(0);
        }
        let path = self.conversations_directory.join(format!("{canonical}.db"));
        match tokio::fs::symlink_metadata(&path).await {
            Ok(metadata) => {
                self.readability.record_readable();
                SessionInventoryAnswer::Complete(usize::from(metadata.is_file()))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.readability.record_readable();
                SessionInventoryAnswer::Complete(0)
            }
            Err(_) => {
                self.readability.record_unreadable("metadata_read_failed");
                UNAVAILABLE
            }
        }
    }
}

impl SessionInventory for AntigravityCliSessionInventory {
    fn lookup_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> InventoryRead<'lookup> {
        Box::pin(async move { self.lookup(session_id).await })
    }

    fn lookup_parts<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
        _deadline: Option<router_clock::ClockInstant>,
    ) -> Vec<SessionInventoryPart<'lookup>> {
        vec![SessionInventoryPart {
            source: SessionInventorySource::AntigravityCli,
            observed: UNAVAILABLE,
            read: self.lookup_session(session_id),
            on_timeout: Some(Box::new(move || {
                self.readability.record_unreadable("no_answer_in_time");
            })),
        }]
    }
}

pub(crate) fn default_antigravity_conversations_directory() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other("HOME is required for Antigravity CLI session discovery")
        })?;
    Ok(home.join(".gemini/antigravity-cli/conversations"))
}

#[cfg(test)]
#[path = "recipient_antigravity_inventory_test.rs"]
mod tests;
