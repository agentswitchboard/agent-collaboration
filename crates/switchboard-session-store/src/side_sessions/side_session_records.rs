//! Stored lease and operation facts, independent of the session wire format.
#[path = "side_session_machine.rs"]
mod machine;
use collaboration_protocol::{EndpointRef, SessionRef};
pub(crate) use machine::SideLifecycleEvent;
use workspace_ids::{
    PersonId, RequestId, SessionId, SessionReadAddress, SideLeaseId, SideSessionId, WorkspaceId,
};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum SideSessionState {
    Active,
    Keeping,
    Kept,
    Disposed,
}

pub struct SideOpening {
    pub id: SideSessionId,
    pub request: RequestId,
    pub lease: SideLeaseId,
    pub owner: PersonId,
    pub workspace: Option<WorkspaceId>,
    pub parent: SessionReadAddress,
    pub child: SessionReadAddress,
    pub endpoint: EndpointRef,
}

pub enum SideCommand {
    Promote { fresh: bool },
    Dispose,
    AlreadyKept,
    AlreadyDisposed,
    KeepInProgress,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LeaseLifetime {
    Followed,
    Keeping(RequestId),
    Unfollowed { since_ms: i64, expires_ms: i64 },
    Kept,
    Disposed,
}

pub struct StoredSideSession {
    pub(crate) id: SideSessionId,
    pub request: RequestId,
    pub(crate) lease: SideLeaseId,
    pub(crate) owner: PersonId,
    pub workspace: Option<WorkspaceId>,
    pub parent: SessionId,
    pub(crate) child: SessionRef,
    pub lifetime: LeaseLifetime,
}

impl StoredSideSession {
    pub fn owner(&self) -> &PersonId {
        &self.owner
    }
    pub fn matches_lease(&self, person: &PersonId, lease: Option<&SideLeaseId>) -> bool {
        person == &self.owner && lease == Some(&self.lease)
    }
    pub fn permits_access(
        &self,
        person: &PersonId,
        lease: Option<&SideLeaseId>,
        now_ms: i64,
    ) -> bool {
        match self.lifetime {
            LeaseLifetime::Kept => true,
            LeaseLifetime::Disposed => false,
            LeaseLifetime::Followed | LeaseLifetime::Keeping(_) => {
                self.matches_lease(person, lease)
            }
            LeaseLifetime::Unfollowed { expires_ms, .. } => {
                now_ms >= 0 && now_ms < expires_ms && self.matches_lease(person, lease)
            }
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Eq, PartialEq)]
#[serde(
    tag = "action",
    content = "reply",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum SideReceipt {
    KeepPending {
        child: SessionReadAddress,
    },
    Opened {
        child: SessionReadAddress,
        parent: SessionReadAddress,
        lease: SideLeaseId,
        workspace: Option<WorkspaceId>,
    },
    Kept {
        session: SessionReadAddress,
    },
    Disposed,
    ForkRefused(ForkRejection),
    ForkFailed(ForkFailure),
    KeepRefused(KeepRejection),
    DisposeRefused(DisposeRejection),
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum ForkRejection {
    NotOfferedByAgent,
    ParentNotOpen,
    ParentIsEphemeral,
    ChatNotLoaded,
    Busy,
    NotPermitted,
}
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum ForkFailure {
    ProviderFailed,
    EndedUnknown,
}
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum KeepRejection {
    NotFound,
    WrongLease,
    AlreadyDisposed,
    NotEphemeral,
    RegistrationFailed,
}
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum DisposeRejection {
    KeepInProgress,
    NotFound,
    WrongLease,
    Kept,
    NotEphemeral,
}

impl SideReceipt {
    pub(crate) fn action(&self) -> &'static str {
        match self {
            Self::Opened { .. } | Self::ForkRefused(_) | Self::ForkFailed(_) => "fork",
            Self::KeepPending { .. } | Self::Kept { .. } | Self::KeepRefused(_) => "keep",
            Self::Disposed | Self::DisposeRefused(_) => "dispose",
        }
    }
    pub(crate) fn consistent_with(&self, state: Option<SideSessionState>) -> bool {
        match self {
            Self::Opened { .. } => state.is_some(),
            Self::KeepPending { .. } => state == Some(SideSessionState::Keeping),
            Self::Kept { .. } => state == Some(SideSessionState::Kept),
            Self::Disposed => state == Some(SideSessionState::Disposed),
            Self::ForkRefused(_)
            | Self::ForkFailed(_)
            | Self::KeepRefused(_)
            | Self::DisposeRefused(_) => state.is_none(),
        }
    }
}

// The final reference is held by the last stream, including overlapping reconnects.
// Dropping it queues the disconnect timestamp without blocking the HTTP task on SQLite.
use std::sync::{Arc, Mutex, Weak};
#[derive(Default)]
pub(crate) struct SideFollows {
    pub(crate) retired: Vec<SessionRef>,
    pub(crate) live: std::collections::HashMap<SideLeaseId, Weak<SideStream>>,
    pub(crate) ended: Arc<Mutex<Vec<(SessionRef, i64)>>>,
    pub(crate) wake: Arc<tokio::sync::Notify>,
}
pub(crate) struct SideStream {
    pub(crate) child: SessionRef,
    pub(crate) now: Box<dyn Fn() -> i64 + Send + Sync>,
    pub(crate) ended: Arc<Mutex<Vec<(SessionRef, i64)>>>,
    pub(crate) wake: Arc<tokio::sync::Notify>,
}
impl Drop for SideStream {
    fn drop(&mut self) {
        self.ended
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((self.child.clone(), (self.now)()));
        self.wake.notify_one();
    }
}
