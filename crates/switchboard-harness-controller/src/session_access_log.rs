//! Session loss and recovery. Only the session identity and bounded reasons cross this boundary.

use collaboration_protocol::SessionId;
use provider_session_machines::session_owner::RouteRetirement;
use switchboard_session_events::{RecordingBehindReason, SaveStatus};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug)]
pub(crate) enum TaskFailure {
    ExecutorStopped,
    Panicked,
    Cancelled,
}

fn save_wait_reason(trouble: Option<RecordingBehindReason>) -> &'static str {
    match trouble {
        None => "notSavedYet",
        Some(RecordingBehindReason::Recovering) => "recovering",
        Some(RecordingBehindReason::Overdue) => "overdue",
        Some(RecordingBehindReason::Busy) => "busy",
        Some(RecordingBehindReason::Stalled) => "stalled",
        Some(RecordingBehindReason::Full) => "full",
        Some(RecordingBehindReason::Damaged) => "damaged",
        Some(RecordingBehindReason::Unavailable) => "unavailable",
    }
}

pub(crate) fn waiting_for_records(session: &SessionId, backlog: SaveStatus) {
    let session_id = String::from(session.clone());
    tracing::warn!(target: "session_access", session_id,
        waiting_publications = backlog.unsaved,
        oldest_unsaved_ms = backlog.oldest_unsaved_ms,
        reason = save_wait_reason(backlog.trouble),
        "session stop waits for unsaved records");
}

pub(crate) fn saved_waiting_records(session: SessionId) {
    let session_id = String::from(session);
    tracing::info!(target: "session_access", session_id, "session saved its waiting records");
}

/// At most this many batches remain at risk. An in-flight write can still
/// be confirmed after a second stop request ends the wait.
pub(crate) fn stopped_with_unsaved_records(
    session: SessionId,
    SaveStatus {
        unsaved: waiting_publications,
        oldest_unsaved_ms,
        lost: refused_publications,
        trouble,
    }: SaveStatus,
) {
    let session_id = String::from(session);
    let reason = if waiting_publications == 0 {
        "alreadyLost"
    } else {
        save_wait_reason(trouble)
    };
    tracing::warn!(target: "session_access", session_id, waiting_publications, refused_publications,
        oldest_unsaved_ms, reason, "session stopped with unsaved records");
}

pub(crate) enum TaskRecovery {
    Replaced,
    Lost,
}

pub(crate) fn task_recovery(
    session: &SessionId,
    failure: TaskFailure,
    outcome: TaskRecovery,
    turn_running: bool,
    SaveStatus {
        unsaved: waiting_publications,
        oldest_unsaved_ms,
        ..
    }: SaveStatus,
) {
    let session_id = String::from(session.clone());
    let reason = match failure {
        TaskFailure::ExecutorStopped => "executorStopped",
        TaskFailure::Panicked => "panicked",
        TaskFailure::Cancelled => "cancelled",
    };
    let message = match outcome {
        TaskRecovery::Replaced => "session task replaced",
        TaskRecovery::Lost => "session task lost without a replacement",
    };
    tracing::warn!(target: "session_access", session_id, reason, turn_running, waiting_publications, oldest_unsaved_ms, "{message}");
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

#[cfg(test)]
#[path = "session_access_log_test.rs"]
mod tests;
