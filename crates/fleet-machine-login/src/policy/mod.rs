//! Pure organization-owned machine-login decisions and guarded change plans.
mod allowance_transitions;
mod decision_support;
mod device_login_decision;
mod enrollment_records;
mod enrollment_transitions;
mod machine_token_decision;
mod revoke_enrollment;
mod workspace_allowance;

pub use allowance_transitions::MAX_ACTIVE_ALLOWANCES_PER_MACHINE;
pub(crate) use decision_support::idle_limit_reached;
pub use decision_support::{DecisionTime, IDLE_EXPIRY_SECONDS};
pub use device_login_decision::decide_device_login;
pub use enrollment_records::*;
pub use machine_token_decision::decide_machine_token;
pub(crate) use machine_token_decision::expire_current_if_idle;
pub use revoke_enrollment::revoke_machine_enrollment;
pub use workspace_allowance::{
    WorkspaceAllowanceAnswer, WorkspaceAllowanceFacts, WorkspaceAllowanceRefusal,
    WorkspaceAllowanceRequest, decide_workspace_allowance, workspace_allowance_permission,
};

#[cfg(test)]
mod policy_fixture;
