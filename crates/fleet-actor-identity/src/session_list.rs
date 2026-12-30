//! Validated request, cursor, and page types for listing registered sessions (R8).
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use serde::{Deserialize, Deserializer, Serialize};
use workspace_ids::{CentralSessionId, MachineId};

use crate::RegisteredSessionRecord;

pub const DEFAULT_SESSION_LIST_PAGE_SIZE: u16 = 25;
pub const MAX_SESSION_LIST_PAGE_SIZE: u16 = 100;
pub const DEFAULT_SESSION_LIST_WINDOW_DAYS: i64 = 30;
pub(crate) const DEFAULT_SESSION_LIST_WINDOW_MILLIS: i64 =
    DEFAULT_SESSION_LIST_WINDOW_DAYS * 24 * 60 * 60 * 1_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct SessionListPageSize(u16);

impl SessionListPageSize {
    pub const DEFAULT: Self = Self(DEFAULT_SESSION_LIST_PAGE_SIZE);
    pub const MAX: Self = Self(MAX_SESSION_LIST_PAGE_SIZE);

    pub const fn get(self) -> u16 {
        self.0
    }
}

impl Default for SessionListPageSize {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("session list page size must be between 1 and {MAX_SESSION_LIST_PAGE_SIZE}")]
pub struct InvalidSessionListPageSize;

impl TryFrom<u16> for SessionListPageSize {
    type Error = InvalidSessionListPageSize;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        if (1..=MAX_SESSION_LIST_PAGE_SIZE).contains(&value) {
            Ok(Self(value))
        } else {
            Err(InvalidSessionListPageSize)
        }
    }
}

impl<'de> Deserialize<'de> for SessionListPageSize {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = u16::deserialize(deserializer)?;
        Self::try_from(raw).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SessionListScope {
    Organization {},
    Workspace {
        workspace_id: workspace_ids::WorkspaceId,
        machine_id: Option<MachineId>,
    },
    Machine {
        machine_id: MachineId,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionListMode {
    #[default]
    LastThirtyDays,
    All,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionListCursor {
    pub scope: SessionListScope,
    pub mode: SessionListMode,
    pub window_anchored_at: EngineTime,
    pub last_registered_at: EngineTime,
    pub last_session_id: CentralSessionId,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListSessionsRequest {
    pub scope: SessionListScope,
    #[serde(default)]
    pub mode: SessionListMode,
    #[serde(default)]
    pub page_size: SessionListPageSize,
    #[serde(default)]
    pub cursor: Option<SessionListCursor>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListSessionsPage {
    pub sessions: Vec<RegisteredSessionRecord>,
    pub skipped: fleet_runtime_ports::SkippedStoredRows,
    pub next_cursor: Option<SessionListCursor>,
}

#[derive(Debug, thiserror::Error)]
pub enum SessionListError {
    #[error(transparent)]
    Store(#[from] StoreFailure),
    #[error("the session list request does not match the transaction's organization")]
    WrongOrganization,
    #[error("the continuation cursor does not match the requested scope or mode")]
    CursorMismatch,
    #[error("the continuation cursor contains an unsupported timestamp")]
    InvalidCursor,
    #[error("the session list time window is outside the supported range")]
    TimeOutOfRange,
}

#[cfg(test)]
#[path = "session_list_test.rs"]
mod tests;
