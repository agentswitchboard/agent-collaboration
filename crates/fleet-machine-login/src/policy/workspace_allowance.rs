//! A person allows a machine to use one workspace, or takes that away.
//!
//! The decision is pure: the caller reads the machine, its current enrollment,
//! the workspace's directory state, the stored pair and any change already
//! recorded under this operation, then commits the returned changes in one
//! guarded batch with the person's authorization floors.
use super::allowance_transitions::{AllowanceEvent, allowance_effect};
use super::decision_support::{DecisionIds, DecisionTime, person_allowance_request_id};
use super::enrollment_records::{
    AllowanceInputs, Decided, EnrollmentChange, EnrollmentFacts, MachineState,
};
use central_storage::StoreFailure;
use fleet_contracts::PersonId;
use fleet_runtime_ports::{IdSource, workspace_decode_error::corrupt};
use fleet_signin::{
    FleetPermission,
    organization_change::{
        MachineAllowanceState, OrganizationChangeOrigin, StoredOrganizationChange,
    },
};
use message_board::{WorkspaceId, WorkspaceState};
use workspace_ids::MachineId;

/// The permission a person must hold to move a pair to `state`.
#[must_use]
pub const fn workspace_allowance_permission(state: MachineAllowanceState) -> &'static str {
    match state {
        MachineAllowanceState::Active => FleetPermission::AllowMachine.as_str(),
        MachineAllowanceState::Withdrawn => FleetPermission::WithdrawMachine.as_str(),
    }
}

/// One person's request to move a machine's pair for one workspace to `state`.
pub struct WorkspaceAllowanceRequest<'request> {
    /// The originating part of the audit record's request id.
    pub operation: &'request str,
    pub person: &'request PersonId,
    pub machine_id: &'request MachineId,
    pub workspace_id: &'request WorkspaceId,
    pub state: MachineAllowanceState,
}

/// What the store already holds for one allowance request.
pub struct WorkspaceAllowanceFacts<'facts> {
    /// The machine, its current enrollment and the observed pair, as
    /// `AllowanceInputs::Selected` naming only the requested workspace.
    pub enrollment: &'facts EnrollmentFacts,
    /// The workspace's directory state; `None` when the organization has no
    /// such workspace.
    pub workspace: Option<WorkspaceState>,
    /// Changes already recorded under this operation id, of any kind, for any
    /// machine or workspace. Two are enough to tell a replay from a conflict.
    pub recorded: &'facts [StoredOrganizationChange],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceAllowanceAnswer {
    /// The operation left the pair in `state`. `updated_at_ms` is when the
    /// operation's answer was recorded: the pair's change time when this
    /// operation changed it, and the confirming time when the pair was already
    /// in `state`. A repeat of the operation answers the same value.
    Applied {
        state: MachineAllowanceState,
        updated_at_ms: i64,
    },
    Refused(WorkspaceAllowanceRefusal),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceAllowanceRefusal {
    MachineNotFound,
    /// The machine is revoked, or it never completed an enrollment.
    MachineRevoked,
    WorkspaceNotFound,
    /// Only an active workspace can be allowed. A machine can still be
    /// withdrawn from a workspace that is being archived or is archived.
    WorkspaceNotActive,
    /// This operation id already recorded a different change.
    Conflict,
}

pub fn decide_workspace_allowance(
    request: &WorkspaceAllowanceRequest<'_>,
    facts: &WorkspaceAllowanceFacts<'_>,
    time: DecisionTime,
    ids: &dyn IdSource,
) -> Result<Decided<WorkspaceAllowanceAnswer>, StoreFailure> {
    use WorkspaceAllowanceAnswer::{Applied, Refused};
    use WorkspaceAllowanceRefusal as Refusal;

    let origin = OrganizationChangeOrigin::Person {
        person_id: request.person.as_str().to_owned(),
        permission_checked: workspace_allowance_permission(request.state).to_owned(),
    };
    let request_id = person_allowance_request_id(request.operation)?;
    // A repeat of this operation answers its first result without writing.
    // Any other change under the operation id, whatever its kind, machine,
    // workspace or state, means the id is spent.
    match facts.recorded {
        [] => {}
        [StoredOrganizationChange::MachineAllowanceChanged(change)]
            if change.request_id == request_id
                && &change.machine_id == request.machine_id
                && change.workspace_id.as_str() == request.workspace_id.as_str()
                && change.state == request.state
                && change.origin == origin =>
        {
            return Ok(Decided::unchanged(Applied {
                state: change.state,
                updated_at_ms: change.created_at_millis.0,
            }));
        }
        [_, ..] => return Ok(Decided::unchanged(Refused(Refusal::Conflict))),
    }
    let Some(machine) = &facts.enrollment.machine else {
        return Ok(Decided::unchanged(Refused(Refusal::MachineNotFound)));
    };
    if &machine.machine_id != request.machine_id {
        return Err(corrupt("login_machines.machine_id"));
    }
    if machine.state == MachineState::Revoked || machine.generation.get() == 0 {
        return Ok(Decided::unchanged(Refused(Refusal::MachineRevoked)));
    }
    // An enrolled machine's current enrollment was checked when the facts were
    // read, so the observed machine row below guards a live enrollment.
    match (facts.workspace, request.state) {
        (None, _) => return Ok(Decided::unchanged(Refused(Refusal::WorkspaceNotFound))),
        (
            Some(WorkspaceState::Archiving | WorkspaceState::Archived),
            MachineAllowanceState::Active,
        ) => {
            return Ok(Decided::unchanged(Refused(Refusal::WorkspaceNotActive)));
        }
        (Some(_), _) => {}
    }
    let AllowanceInputs::Selected(selected) = &facts.enrollment.allowances else {
        return Err(corrupt("login_machine_allowances.selected"));
    };
    if selected.len() != 1 {
        return Err(corrupt("login_machine_allowances.selected"));
    }
    let observed = selected
        .get(request.workspace_id)
        .ok_or_else(|| corrupt("login_machine_allowances.selected"))?
        .as_ref();
    let event = match request.state {
        MachineAllowanceState::Active => AllowanceEvent::PersonAllowedWorkspace,
        MachineAllowanceState::Withdrawn => AllowanceEvent::PersonWithdrewWorkspace,
    };
    let record = DecisionIds(ids).keyed_allowance_change(
        request_id,
        &origin,
        &machine.machine_id,
        request.workspace_id,
        request.state,
        time,
    )?;
    let change = match allowance_effect(observed, event)? {
        Some(effect) => EnrollmentChange::RecordAllowance { record, effect },
        // Already in the requested state, or a withdrawal of a pair that was
        // never allowed. The pair stays as it is, but the operation id is
        // still spent on this answer: a later change to the pair by another
        // operation must not let a repeat of this one decide afresh.
        None => EnrollmentChange::RecordUnchangedAllowance(record),
    };
    Ok(Decided::writing(
        Applied {
            state: request.state,
            updated_at_ms: time.now_ms,
        },
        vec![change],
        time.now_ms,
    ))
}

#[cfg(test)]
#[path = "workspace_allowance_test.rs"]
mod tests;
