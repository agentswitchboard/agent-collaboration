//! Machine enrollment decisions and their organization-owned storage statements.
#![forbid(unsafe_code)]

mod enrollment_reads;
pub use enrollment_reads::{read_current_session_enrollment, read_machine_label};
pub use message_board::MachineLabel;
pub mod enrollment_row_codec;
pub mod enrollment_row_values;
mod enrollment_writes;
pub mod link_authority;
pub mod link_transitions;
mod machine_login_service;
mod organization_machine_reads;
pub mod policy;
pub mod receipt_authority;

pub use machine_login_service::{
    MachineLoginPlan, MachineLoginService, PersonWorkspaceAllowance, PreparedEnrollmentRevocation,
};
pub use organization_machine_reads::{
    MachineListFilter, MachineWorkspaceAllowanceRecord, MachineWorkspaceScope,
    OrganizationMachineRecord, OrganizationMachineRecordPage,
};

mod session_enrollment_reads;
pub use session_enrollment_reads::{
    SessionEnrollmentStatus, read_session_enrollment, read_session_enrollments_batch,
};
mod session_workspace_reads;
pub use session_workspace_reads::{
    AllowanceGeneration, SessionWorkspaceStanding, read_active_allowance_generation,
    read_session_workspace_standing, read_session_workspace_standings_batch,
};
