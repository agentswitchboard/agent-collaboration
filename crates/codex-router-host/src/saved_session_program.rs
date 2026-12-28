#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Shared saved-program lookup from `credentials.sqlite` for approval notices,
//! message notices, and wakes so every delivery path reuses one source of truth.

use std::sync::{Arc, OnceLock};

use futures_util::future::BoxFuture;
use switchboard_credentials_store::{
    CredentialsStore, SessionCredentialStoreError, StoredCredentialHarness,
};
use workspace_ids::{CentralSessionId, SessionRef};

use crate::recipient_inventory_readability::InventoryReadabilityLog;

/// `credentials.sqlite`, installed once the Host opens it.
pub(crate) type NoticeCredentials = Arc<OnceLock<Arc<tokio::sync::Mutex<CredentialsStore>>>>;

/// A resolved local target and its saved program from `credentials.sqlite`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ResolvedNoticeTarget {
    pub(crate) target: SessionRef,
    /// Saved program from `credentials.sqlite` (`None` only in synthetic unit tests).
    pub(crate) program: Option<StoredCredentialHarness>,
}

pub(crate) type CentralTargetLookup = Arc<
    dyn Fn(CentralSessionId) -> BoxFuture<'static, Result<Option<ResolvedNoticeTarget>, ()>>
        + Send
        + Sync,
>;

/// Why reading a session's saved program from `credentials.sqlite` failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SavedProgramLookupError {
    /// The credentials store is not ready or could not be queried.
    StoreUnreadable,
    /// One stored credential row could not be decoded; the store itself is readable.
    CorruptRow,
}

pub(crate) type SavedProgramLookup = Arc<
    dyn Fn(
            SessionRef,
        )
            -> BoxFuture<'static, Result<Option<StoredCredentialHarness>, SavedProgramLookupError>>
        + Send
        + Sync,
>;

/// Tracks store-level readability separately from single corrupt credential rows so a
/// damaged row beside readable rows never flaps the log on every mark.
pub(crate) struct SavedProgramReadability {
    store: InventoryReadabilityLog,
    corrupt_row: InventoryReadabilityLog,
}

impl SavedProgramReadability {
    pub(crate) const fn new() -> Self {
        Self {
            store: InventoryReadabilityLog::new("saved_session_program"),
            corrupt_row: InventoryReadabilityLog::new("saved_session_program"),
        }
    }

    pub(crate) fn record_outcome(
        &self,
        result: Result<Option<StoredCredentialHarness>, SavedProgramLookupError>,
    ) -> Option<StoredCredentialHarness> {
        match result {
            Ok(program) => {
                self.store.record_readable();
                program
            }
            Err(SavedProgramLookupError::CorruptRow) => {
                self.store.record_readable();
                self.corrupt_row.record_unreadable("corrupt_saved_program");
                None
            }
            Err(SavedProgramLookupError::StoreUnreadable) => {
                self.store.record_unreadable("saved_program_unreadable");
                None
            }
        }
    }
}

/// Which awake delivery tiers a message notice or wake should ask, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AwakeTierPlan {
    CodexOnly,
    ClaudeOnly,
    Neither,
    CodexThenClaude,
}

impl AwakeTierPlan {
    pub(crate) const fn for_program(program: Option<StoredCredentialHarness>) -> Self {
        match program {
            Some(StoredCredentialHarness::Codex) => Self::CodexOnly,
            Some(StoredCredentialHarness::Claude) => Self::ClaudeOnly,
            Some(StoredCredentialHarness::Cursor | StoredCredentialHarness::Antigravity) => {
                Self::Neither
            }
            None => Self::CodexThenClaude,
        }
    }
}

/// Resolves a Central session id to its local target and saved program (approval notices).
pub(crate) fn lookup_by_central_id(credentials: NoticeCredentials) -> CentralTargetLookup {
    Arc::new(move |session| {
        let slot = credentials.clone();
        Box::pin(async move {
            let store = slot.get().ok_or(())?;
            let row = store
                .lock()
                .await
                .lookup_session_credential_by_central_id(&session)
                .await
                .map_err(|_| ())?;
            Ok(row.map(|r| ResolvedNoticeTarget {
                target: SessionRef {
                    machine_id: r.machine_id,
                    session_id: r.agent_session_id,
                },
                program: Some(r.agent_program),
            }))
        })
    })
}

/// Resolves an agent session target to its saved program on the same machine (message notices
/// and wakes). Returns `Ok(None)` when the session has no saved credential on this machine.
pub(crate) fn lookup_saved_program(credentials: NoticeCredentials) -> SavedProgramLookup {
    Arc::new(move |target| {
        let slot = credentials.clone();
        Box::pin(async move {
            let store = slot.get().ok_or(SavedProgramLookupError::StoreUnreadable)?;
            let row = store
                .lock()
                .await
                .lookup_session_credential_by_agent_session_id(&target.session_id)
                .await
                .map_err(|error| match error {
                    SessionCredentialStoreError::InvalidRecord => {
                        SavedProgramLookupError::CorruptRow
                    }
                    SessionCredentialStoreError::Collision
                    | SessionCredentialStoreError::StaleAttachmentGeneration { .. }
                    | SessionCredentialStoreError::TransitionConflict
                    | SessionCredentialStoreError::NotFound
                    | SessionCredentialStoreError::Database(_) => {
                        SavedProgramLookupError::StoreUnreadable
                    }
                })?;
            Ok(row
                .filter(|r| r.machine_id == target.machine_id)
                .map(|r| r.agent_program))
        })
    })
}
