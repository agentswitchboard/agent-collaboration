//! Commands and declared rows in; guarded batches and decisions out. No IO.
mod backlog_rules;
mod dependency_rules;
mod list_rules;
pub mod mcp_account_access_machine;
pub mod mcp_operation_machine;
pub mod mcp_tool_approval_machine;
mod organization_rules;
pub mod person_direct_send_rules;
mod read_rules;
mod reference_rules;
mod role_rules;
pub mod session_approval_machine;
mod statement_plans;
mod status_rules;
mod thread_rules;
mod work_log_entry_machine;
mod work_log_rules;
pub mod workspace_bot_rules;
pub mod workspace_collaboration_checkpoints;
pub mod workspace_collaboration_machine;
mod workspace_directory_rules;
pub mod workspace_join_request_machine;
pub mod workspace_membership_machine;

pub use backlog_rules::*;
pub use dependency_rules::*;
pub use list_rules::*;
pub use organization_rules::*;
pub use read_rules::*;
pub use reference_rules::*;
pub use role_rules::*;
pub use statement_plans::{CallerKind, RulePlan, WriteContext};
pub use status_rules::*;
pub use thread_rules::*;
pub use work_log_rules::*;
pub use workspace_bot_rules::*;
pub use workspace_collaboration_checkpoints::*;
pub use workspace_collaboration_machine::*;
pub use workspace_directory_rules::*;

#[cfg(test)]
#[path = "rule_fixtures.rs"]
mod fixtures;

#[cfg(test)]
#[path = "workspace_collaboration_property_test.rs"]
mod workspace_collaboration_property_tests;

#[cfg(test)]
#[path = "workspace_collaboration_checkpoints_property_test.rs"]
mod workspace_collaboration_checkpoints_property_tests;

#[cfg(test)]
#[path = "workspace_bot_pbt_test.rs"]
mod workspace_bot_pbt_tests;
