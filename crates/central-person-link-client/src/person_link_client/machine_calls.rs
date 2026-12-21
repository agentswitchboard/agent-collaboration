//! The person link's machine calls: the whole machine list and one allowance change.
use central_link_protocol::person_link_rpc::{
    ListOrganizationMachines, MachineAllowanceState, OrganizationMachine,
    OrganizationMachineStateFilter, PERSON_MACHINE_PAGE_LIMIT, PersonMachinePageLimit,
    RevokeOrganizationMachineEnrollment, RevokeOrganizationMachineEnrollmentResult as Removal,
    SetMachineWorkspaceAllowance, SetMachineWorkspaceAllowanceResult,
};
use workspace_ids::{MachineId, RequestId, WorkspaceId};

use super::{Answered, CallFailure, PersonLinkClient, WriteProgress};
use crate::{
    PersonLinkError,
    connection_machine::{PersonCall, PersonReply},
};

impl PersonLinkClient {
    /// Every machine matching `state_filter`, fetched page by page.
    pub async fn list_machines(
        &mut self,
        state_filter: OrganizationMachineStateFilter,
    ) -> Result<Vec<OrganizationMachine>, PersonLinkError> {
        let limit = PersonMachinePageLimit::try_from(PERSON_MACHINE_PAGE_LIMIT)
            .map_err(|_| PersonLinkError::MachineCursor)?;
        let operation_id = self.mint_operation_id()?;
        let mut after = None;
        let mut machines = Vec::new();
        loop {
            let reply = self
                .call(PersonCall::ListMachines(ListOrganizationMachines {
                    operation_id: operation_id.clone(),
                    after: after.clone(),
                    limit,
                    state_filter,
                }))
                .await
                .map_err(CallFailure::read_error)?;
            let PersonReply::Machines(page) = reply else {
                return Err(PersonLinkError::Protocol);
            };
            machines.extend(page.machines);
            match page.next {
                Some(next)
                    if after
                        .as_ref()
                        .is_none_or(|previous: &MachineId| &next > previous) =>
                {
                    after = Some(next);
                }
                Some(_) => return Err(PersonLinkError::MachineCursor),
                None => return Ok(machines),
            }
        }
    }

    /// Moves one machine's allowance for one workspace to `state` under a
    /// fresh operation ID. The link replays that same ID while this call
    /// reconnects. Once the call was sent and no answer to that first attempt
    /// came back, the change may have been applied: that is
    /// `AllowanceAnswerLost`, never a plain failure, because a new call would
    /// be a new change that could undo a newer one made in between.
    pub async fn set_machine_workspace_allowance(
        &mut self,
        machine_id: MachineId,
        workspace_id: WorkspaceId,
        state: MachineAllowanceState,
    ) -> Result<SetMachineWorkspaceAllowanceResult, PersonLinkError> {
        let operation_id = self.mint_operation_id()?;
        let reply = self
            .call_with_progress(PersonCall::SetMachineWorkspaceAllowance(
                SetMachineWorkspaceAllowance {
                    operation_id,
                    machine_id,
                    workspace_id,
                    state,
                },
            ))
            .await;
        allowance_outcome(reply)
    }

    /// The operation ID correlates audit entries. A repeat observes the current enrollment state.
    pub async fn revoke_machine_enrollment(
        &mut self,
        enrollment_id: fleet_identity_protocol::EnrollmentId,
        operation_id: Option<RequestId>,
    ) -> Result<Removal, PersonLinkError> {
        let operation_id = self.write_id(operation_id)?;
        let reply = self
            .call_with_progress(PersonCall::RevokeMachine(
                RevokeOrganizationMachineEnrollment {
                    operation_id: operation_id.clone(),
                    enrollment_id,
                },
            ))
            .await;
        revocation_outcome(operation_id, reply)
    }
}

pub(super) fn revocation_outcome(
    operation_id: RequestId,
    reply: Result<Answered, CallFailure>,
) -> Result<Removal, PersonLinkError> {
    match reply {
        Ok(Answered {
            reply: PersonReply::MachineRevocation(Removal::Refused { .. }),
            write_progress: WriteProgress::Replay,
        }) => Err(PersonLinkError::MachineRevocationAnswerLost { operation_id }),
        Ok(Answered {
            reply: PersonReply::MachineRevocation(answer),
            ..
        }) => Ok(answer),
        Err(CallFailure::AfterFirstWrite(error @ PersonLinkError::CallRefused(_))) => Err(error),
        Err(failure @ CallFailure::BeforeWrite(_)) => Err(failure.read_error()),
        Ok(_) | Err(CallFailure::AfterFirstWrite(_) | CallFailure::AfterReplay(_)) => {
            Err(PersonLinkError::MachineRevocationAnswerLost { operation_id })
        }
    }
}

/// What one allowance call tells the caller. Central checks permission and
/// second factor before it looks for the operation's receipt, so a typed
/// refusal of a replay is no answer to the attempt before it, which may have
/// committed. `Applied` answers the operation on any attempt.
fn allowance_outcome(
    reply: Result<Answered, CallFailure>,
) -> Result<SetMachineWorkspaceAllowanceResult, PersonLinkError> {
    match reply {
        Ok(Answered {
            reply: PersonReply::MachineAllowance(SetMachineWorkspaceAllowanceResult::Refused { .. }),
            write_progress: WriteProgress::Replay,
        }) => Err(PersonLinkError::AllowanceAnswerLost),
        Ok(Answered {
            reply: PersonReply::MachineAllowance(result),
            ..
        }) => Ok(result),
        Ok(_) => Err(PersonLinkError::AllowanceAnswerLost),
        // Central answered the only attempt with a refusal, so nothing changed.
        Err(CallFailure::AfterFirstWrite(PersonLinkError::CallRefused(reason))) => {
            Err(PersonLinkError::CallRefused(reason))
        }
        // A refusal of a replay says nothing about the attempt before it.
        Err(CallFailure::AfterFirstWrite(_) | CallFailure::AfterReplay(_)) => {
            Err(PersonLinkError::AllowanceAnswerLost)
        }
        Err(failure @ CallFailure::BeforeWrite(_)) => Err(failure.read_error()),
    }
}

#[cfg(test)]
#[path = "machine_calls_test.rs"]
mod tests;
