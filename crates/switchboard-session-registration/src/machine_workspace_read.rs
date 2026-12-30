//! The one machine-link directory read. A stale link never supplies a choice.
use crate::WorkspaceSelectionError;
use central_link_protocol::machine_workspaces_rpc::{
    MachineWorkspace, MachineWorkspacesReply, ReadMachineWorkspaces, ReadMachineWorkspacesRpc,
    valid_workspace_list,
};
use switchboard_message_system::{
    CentralWorkOutcome, CentralWorkPort, CentralWorkRefusalStatus, RegisteredWorkLink,
};

pub(crate) fn link_error(status: CentralWorkRefusalStatus) -> WorkspaceSelectionError {
    use CentralWorkRefusalStatus as Status;
    match status {
        Status::NotEnrolled => WorkspaceSelectionError::NotEnrolled,
        Status::EnrollmentEnded => WorkspaceSelectionError::EnrollmentEnded,
        Status::EnrollmentMismatch => WorkspaceSelectionError::EnrollmentMismatch,
        Status::EnrollmentUnreadable => WorkspaceSelectionError::EnrollmentUnreadable,
        Status::Stopping | Status::Stopped | Status::RunRetired => {
            WorkspaceSelectionError::Stopping
        }
        Status::LinkChanged
        | Status::Starting
        | Status::Connecting
        | Status::Registering
        | Status::Restarting
        | Status::RegistrationFailed
        | Status::Fault => WorkspaceSelectionError::CentralLinkUnavailable,
    }
}

/// Reject a stale reply even when the replacement socket serves the same enrollment.
pub(crate) fn require_current_link(
    calls: &CentralWorkPort,
    expected: &RegisteredWorkLink,
) -> Result<(), WorkspaceSelectionError> {
    let current = calls.registered_link().map_err(|r| link_error(r.status))?;
    if current.enrollment() != expected.enrollment() {
        return Err(WorkspaceSelectionError::EnrollmentMismatch);
    }
    if &current != expected {
        return Err(WorkspaceSelectionError::CentralLinkUnavailable);
    }
    Ok(())
}

pub(crate) async fn read_allowed(
    calls: &CentralWorkPort,
    link: &RegisteredWorkLink,
    clock: &dyn router_clock::RuntimeClock,
) -> Result<Vec<MachineWorkspace>, WorkspaceSelectionError> {
    use WorkspaceSelectionError as Error;
    let outcome = calls
        .call_on::<ReadMachineWorkspacesRpc>(
            link,
            link.enrollment().organization_id.clone(),
            ReadMachineWorkspaces {},
            clock.monotonic_now().after(crate::CALL_BUDGET),
        )
        .await;
    match outcome {
        CentralWorkOutcome::Answered(MachineWorkspacesReply::Answered { workspaces }) => {
            require_current_link(calls, link)?;
            if !valid_workspace_list(&workspaces) {
                return Err(Error::DirectoryInvalid);
            }
            Ok(workspaces)
        }
        CentralWorkOutcome::Answered(MachineWorkspacesReply::Revoked {}) => {
            Err(Error::EnrollmentEnded)
        }
        CentralWorkOutcome::RefusedByLink(refusal) => Err(link_error(refusal.status)),
        CentralWorkOutcome::RefusedByCentral(_) => Err(Error::CentralRefused),
        CentralWorkOutcome::AnswerLost(_) => Err(Error::AnswerLost),
        CentralWorkOutcome::NotReached(_) => Err(Error::NotReached),
    }
}
