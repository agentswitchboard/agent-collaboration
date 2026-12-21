//! Organization machine listings and workspace allowance changes exposed by the person link.

pub use central_link_protocol::person_link_rpc::{
    MAX_ACTIVE_ALLOWANCES_PER_MACHINE, MachineAllowanceState, OrganizationMachine,
    OrganizationMachinePresence, OrganizationMachineState, OrganizationMachineStateFilter,
    OrganizationMachineWorkspaceAllowance, RevokeOrganizationMachineEnrollmentRefusal,
    RevokeOrganizationMachineEnrollmentResult, SetMachineWorkspaceAllowanceRefusal,
    SetMachineWorkspaceAllowanceResult,
};
pub use fleet_identity_protocol::EnrollmentId;
pub use workspace_ids::{MachineId, WorkspaceId};
