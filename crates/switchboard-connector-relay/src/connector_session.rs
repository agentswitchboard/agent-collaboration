//! The session a connector call belongs to, as Central knows it.

use central_link_protocol::WorkLinkEnrollment;
use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use workspace_ids::{CentralSessionId, RouterRunId, WorkspaceId};

/// Everything a connector token is bound to. Two values that differ never share a token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConnectorSession {
    pub central_session_id: CentralSessionId,
    pub workspace_id: WorkspaceId,
    pub enrollment: WorkLinkEnrollment,
    pub router_run_id: RouterRunId,
}

/// Why a session has no place at the Portal now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionUnavailable {
    MacNotEnrolled,
    EnrollmentEnded,
    NotRegistered,
    SessionEnded,
    /// The registration belongs to an earlier enrollment of this Mac.
    EarlierEnrollment,
    CentralNotConnected,
    RouterStopping,
    StoreUnreadable,
}

impl SessionUnavailable {
    /// Whether the session's tokens are over with it. A pause says nothing about the session;
    /// Central checks each call anyway.
    pub(crate) const fn is_over(self) -> bool {
        match self {
            Self::CentralNotConnected | Self::StoreUnreadable => false,
            Self::MacNotEnrolled
            | Self::EnrollmentEnded
            | Self::NotRegistered
            | Self::SessionEnded
            | Self::EarlierEnrollment
            | Self::RouterStopping => true,
        }
    }
}

/// The registration and link owners answer who a local session is.
pub trait ConnectorSessions: Send + Sync {
    fn find<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, Result<ConnectorSession, SessionUnavailable>>;

    /// Watches registrations and the link. Take it before the first `find`, so no change
    /// between the two is missed.
    fn changes(&self) -> BoxFuture<'_, Box<dyn SessionChanges>>;
}

pub trait SessionChanges: Send {
    /// Resolves after something `find` reads may have changed; never, once nothing can change.
    fn changed(&mut self) -> BoxFuture<'_, ()>;
}
