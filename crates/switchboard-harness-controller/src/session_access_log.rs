//! Session loss and recovery. Only the session identity and bounded reasons cross this boundary.

use collaboration_protocol::SessionId;
use provider_session_machines::session_owner::{
    PublicationGap, PublicationStatus, RouteRetirement,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug)]
pub(crate) enum TaskFailure {
    ExecutorStopped,
    Panicked,
    Cancelled,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct PublicationBacklog {
    pub(crate) waiting_publications: usize,
    pub(crate) oldest_unsaved_ms: u64,
    pub(crate) refused_publications: usize,
}

pub(crate) fn waiting_for_records(session: &SessionId, backlog: PublicationBacklog) {
    let session_id = String::from(session.clone());
    tracing::warn!(target: "session_access", session_id,
        waiting_publications = backlog.waiting_publications,
        oldest_unsaved_ms = backlog.oldest_unsaved_ms,
        "session stop waits for unsaved records");
}

pub(crate) fn saved_waiting_records(session: SessionId) {
    let session_id = String::from(session);
    tracing::info!(target: "session_access", session_id, "session saved its waiting records");
}

pub(crate) fn stopped_with_unsaved_records(
    session: SessionId,
    PublicationBacklog {
        waiting_publications,
        oldest_unsaved_ms,
        refused_publications,
    }: PublicationBacklog,
) {
    let session_id = String::from(session);
    tracing::warn!(target: "session_access", session_id, waiting_publications, refused_publications, oldest_unsaved_ms, "session stopped with unsaved records");
}

pub(crate) fn task_replaced(
    session: &SessionId,
    failure: TaskFailure,
    turn_running: bool,
    PublicationBacklog {
        waiting_publications,
        oldest_unsaved_ms,
        ..
    }: PublicationBacklog,
) {
    let session_id = String::from(session.clone());
    let reason = match failure {
        TaskFailure::ExecutorStopped => "executorStopped",
        TaskFailure::Panicked => "panicked",
        TaskFailure::Cancelled => "cancelled",
    };
    tracing::warn!(target: "session_access", session_id, reason, turn_running, waiting_publications, oldest_unsaved_ms, "session task replaced");
}

#[derive(Clone, Copy)]
pub(crate) enum AccessEnd {
    TaskEnded,
    ConnectionLost,
    RunLost,
    RestoreFailed,
    ActivationRefused,
    Closed,
    EndedByCentral,
}

impl From<RouteRetirement> for AccessEnd {
    fn from(reason: RouteRetirement) -> Self {
        match reason {
            RouteRetirement::ConnectionLost => Self::ConnectionLost,
            RouteRetirement::RunLost => Self::RunLost,
            RouteRetirement::RestoreFailed => Self::RestoreFailed,
            RouteRetirement::Closed => Self::Closed,
        }
    }
}

pub(crate) fn access_revoked(
    session: &SessionId,
    ending: AccessEnd,
    revoked: bool,
    shutdown: &CancellationToken,
) {
    if !revoked || shutdown.is_cancelled() {
        return;
    }
    let session_id = String::from(session.clone());
    let cause = match ending {
        AccessEnd::TaskEnded => "taskEnded",
        AccessEnd::ConnectionLost => "connectionLost",
        AccessEnd::RunLost => "runLost",
        AccessEnd::RestoreFailed => "restoreFailed",
        AccessEnd::ActivationRefused => "activationRefused",
        AccessEnd::Closed => "closed",
        AccessEnd::EndedByCentral => "endedByCentral",
    };
    match ending {
        AccessEnd::Closed | AccessEnd::EndedByCentral => {
            tracing::info!(target: "session_access", session_id, cause, "session access revoked");
        }
        _ => tracing::warn!(target: "session_access", session_id, cause, "session access revoked"),
    }
}

pub(crate) enum RecordChange {
    FellBehind {
        reason: PublicationGap,
        waiting: usize,
    },
    CaughtUp,
}

impl RecordChange {
    pub(crate) fn between(
        previous: PublicationStatus,
        current: PublicationStatus,
        waiting: usize,
    ) -> Option<Self> {
        match (previous, current) {
            (PublicationStatus::Current, PublicationStatus::Degraded { reason, .. }) => {
                Some(Self::FellBehind { reason, waiting })
            }
            (PublicationStatus::Degraded { .. }, PublicationStatus::Current) => {
                Some(Self::CaughtUp)
            }
            _ => None,
        }
    }

    pub(crate) fn log(self, session: &SessionId) {
        let session_id = String::from(session.clone());
        match self {
            Self::FellBehind { reason, waiting } => {
                let cause = match reason {
                    PublicationGap::Refused => "saveRefused",
                    PublicationGap::Expired => "saveTimedOut",
                };
                tracing::warn!(target: "session_access", session_id, cause, waiting, "session record fell behind");
            }
            Self::CaughtUp => {
                tracing::info!(target: "session_access", session_id, "session record caught up")
            }
        }
    }
}

#[cfg(test)]
#[path = "session_access_log_test.rs"]
mod tests;
