//! The Mac owner's Switchboard link for one session approval, and `--wait`
//! for their decision (owner decisions D118 and D122; `initiative/D119` P1).
//!
//! The CLI never decides anything: it reads the approval from the running
//! Host over `host.sock`, which asks Central, and stops once Central reports
//! it settled. Central keeps pending approvals for 24 hours. The CLI polls
//! for at most 16 minutes. Retrying `codex-router session admit` later can
//! reuse the same pending or approved admission while it remains usable.

use std::{path::Path, time::Duration};

use codex_router_host::{
    OperatorRequest, SessionApprovalStanding, SessionApprovalSummary, TerminalClassification,
    WorkspaceSelectionError,
};
use router_clock::RuntimeClock;

use crate::host_command::operator_client::{OperatorClientError, request_operator_terminal};
use crate::session_command_contract::SessionCommandError;

/// How long `--wait` lets pass between two reads of the approval.
pub(crate) const APPROVAL_POLL_INTERVAL: Duration = Duration::from_secs(3);

/// Bound interactive polling, including reads and pauses, independently
/// of Central's 24-hour approval lifetime.
pub(crate) const APPROVAL_WAIT_LIMIT: Duration = Duration::from_secs(16 * 60);

pub(crate) const CONSECUTIVE_TRANSIENT_FAILURE_LIMIT: Duration = Duration::from_secs(60);

/// The longest one Central exchange through the Host may take.
pub(crate) const CHECK_REQUEST_DEADLINE: Duration = Duration::from_secs(30);

/// Reads the active Sign-in origin from this Router's enrollment metadata.
#[cfg(unix)]
pub(crate) async fn resolve_approval_origin(
    router_root: &Path,
) -> Result<String, SessionCommandError> {
    use switchboard_machine_enrollment::EnrollmentMetadata;
    use switchboard_machine_enrollment_store::{
        MachineEnrollmentStatus, read_machine_enrollment_status_in_directory,
    };

    match read_machine_enrollment_status_in_directory(router_root).await {
        Ok(MachineEnrollmentStatus::Present {
            metadata: EnrollmentMetadata::Active { deployment, .. },
            ..
        }) => Ok(deployment
            .origin()
            .as_str()
            .trim_end_matches('/')
            .to_owned()),
        Ok(
            MachineEnrollmentStatus::MachineAbsent
            | MachineEnrollmentStatus::DatabaseAbsent
            | MachineEnrollmentStatus::Present {
                metadata: EnrollmentMetadata::Empty | EnrollmentMetadata::Ended { .. },
                ..
            },
        ) => Err(SessionCommandError::MissingApprovalOrigin),
        Err(error) => Err(SessionCommandError::EnrollmentRead(error.to_string())),
    }
}

#[cfg(not(unix))]
pub(crate) async fn resolve_approval_origin(
    _router_root: &Path,
) -> Result<String, SessionCommandError> {
    Err(SessionCommandError::MissingApprovalOrigin)
}

#[cfg(unix)]
pub(crate) fn validate_approval_origin(origin: &str) -> Result<String, SessionCommandError> {
    use switchboard_machine_enrollment::SignInDeployment;

    let origin =
        reqwest::Url::parse(origin).map_err(|_| SessionCommandError::MissingApprovalOrigin)?;
    let deployment =
        SignInDeployment::new(origin).map_err(|_| SessionCommandError::MissingApprovalOrigin)?;
    Ok(deployment
        .origin()
        .as_str()
        .trim_end_matches('/')
        .to_owned())
}

#[cfg(not(unix))]
pub(crate) fn validate_approval_origin(_origin: &str) -> Result<String, SessionCommandError> {
    Err(SessionCommandError::MissingApprovalOrigin)
}

/// The page where the Mac owner approves or declines this request.
pub(crate) fn approval_link(
    origin: &str,
    approval_id: &str,
) -> Result<String, SessionCommandError> {
    let origin = validate_approval_origin(origin)?;
    Ok(format!("{origin}/approvals/{approval_id}"))
}

/// Ask the Host for `request`'s session approval, a raised full-access
/// approval or one approval read back, answering within `budget`.
pub(crate) async fn session_approval_over_socket(
    socket: &Path,
    request: OperatorRequest,
    clock: &dyn RuntimeClock,
    budget: Duration,
) -> Result<SessionApprovalSummary, SessionCommandError> {
    let terminal = request_operator_terminal(socket, request, clock, budget).await?;
    if terminal.classification() != TerminalClassification::Succeeded {
        return Err(SessionCommandError::ApprovalCall(
            terminal.message().to_owned(),
        ));
    }
    terminal
        .session_approval()
        .cloned()
        .ok_or(SessionCommandError::MissingSessionApproval)
}

/// Whether an unsuccessful approval read can be repeated for the same card.
pub(crate) enum ApprovalPollError {
    Transient(SessionCommandError),
    Permanent(SessionCommandError),
}

impl From<SessionCommandError> for ApprovalPollError {
    fn from(error: SessionCommandError) -> Self {
        match error {
            SessionCommandError::Operator(
                OperatorClientError::Connect(_)
                | OperatorClientError::HostNotRunning
                | OperatorClientError::Read(_)
                | OperatorClientError::Write(_)
                | OperatorClientError::Timeout
                | OperatorClientError::MissingTerminal,
            )
            | SessionCommandError::Selection(
                WorkspaceSelectionError::CentralLinkUnavailable
                | WorkspaceSelectionError::NotReached
                | WorkspaceSelectionError::AnswerLost
                | WorkspaceSelectionError::Stopping,
            ) => Self::Transient(error),
            _ => Self::Permanent(error),
        }
    }
}

/// Bound the whole wait and each uninterrupted outage, including in-flight reads.
/// A successful pending reply starts the next outage with a fresh budget.
pub(crate) async fn wait_for_owner(
    clock: &dyn RuntimeClock,
    approval_id: &str,
    mut read: impl AsyncFnMut(Duration) -> Result<SessionApprovalSummary, ApprovalPollError>,
) -> Result<SessionApprovalSummary, SessionCommandError> {
    let deadline = clock.monotonic_now().after(APPROVAL_WAIT_LIMIT);
    let mut first_transient_at: Option<router_clock::ClockInstant> = None;
    let mut last_transient = None;
    let still_pending = |cause: Option<SessionCommandError>| SessionCommandError::StillPending {
        approval_id: approval_id.to_owned(),
        last_failure: cause.map(Box::new),
    };
    let cutoff = |start: router_clock::ClockInstant| {
        deadline.min(start.after(CONSECUTIVE_TRANSIENT_FAILURE_LIMIT))
    };
    loop {
        let attempt_started_at = clock.monotonic_now();
        let effective_deadline = first_transient_at.map_or(deadline, cutoff);
        let left = effective_deadline.saturating_duration_since(attempt_started_at);
        if left.is_zero() {
            return Err(still_pending(last_transient));
        }
        let reply = tokio::select! {
            biased;
            () = clock.sleep_until(effective_deadline) => return Err(still_pending(last_transient)),
            reply = read(left.min(CHECK_REQUEST_DEADLINE)) => reply,
        };
        let pause_until = match reply {
            Ok(approval) => {
                first_transient_at = None;
                last_transient = None;
                if clock.monotonic_now() >= deadline {
                    return Err(still_pending(None));
                }
                if approval.standing.is_settled() {
                    return Ok(approval);
                }
                deadline
            }
            Err(ApprovalPollError::Permanent(error)) => return Err(error),
            Err(ApprovalPollError::Transient(error)) => {
                last_transient = Some(error);
                cutoff(*first_transient_at.get_or_insert(attempt_started_at))
            }
        };
        let left = pause_until.saturating_duration_since(clock.monotonic_now());
        if left.is_zero() {
            return Err(still_pending(last_transient));
        }
        clock.sleep_for(left.min(APPROVAL_POLL_INTERVAL)).await;
    }
}

/// A settled approval the waiting command may act on: approved and unused.
pub(crate) fn approved(approval: SessionApprovalSummary) -> Result<String, SessionCommandError> {
    match approval.standing {
        SessionApprovalStanding::Approved => Ok(approval.approval_id),
        standing => Err(SessionCommandError::NotApproved {
            approval_id: approval.approval_id,
            standing,
        }),
    }
}

#[cfg(test)]
#[path = "session_approval_wait_test.rs"]
mod tests;
