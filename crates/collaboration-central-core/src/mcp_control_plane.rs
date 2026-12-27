//! The non-secret MCP control plane inside `CentralObject`
//! (`switchboard-mcp-portal` DEL-MP-1a; M1, M2; D8, D10–D15): catalog,
//! account metadata, C1 attachments, subject grants, exact-tool rules,
//! preview -> confirm proposals, permission history, System 2 `mcp_tool_call`
//! approvals and E6 operations, all in Central's one SQLite database so an
//! approval's consumption and its operation's arming commit in one
//! transaction. No upstream secret is ever stored here (D4).
mod caller_standing;
mod catalog_rows;
mod connect_grant_redemption;
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
pub mod connect_grant_scenario;
mod control_plane;
mod due_sweeps;
mod governance_attachments;
mod governance_catalog;
mod governance_proposals;
mod intent_digest;
mod operation_rows;
mod person_calls;
mod person_write_authority;
mod policy_evaluator;
mod portal_calls;
mod proposal_rows;
mod sql_columns;
mod tool_approval_decisions;
mod tool_approval_list_queries;
mod tool_approval_rows;
mod tool_approval_writes;
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
pub mod tool_arguments_scenario;
mod tool_arming;
mod tool_calls;
mod tool_settlement;
mod workspace_policy_rows;

pub use caller_standing::{McpCallerIdentity, VerifiedMcpCaller};
pub use control_plane::McpControlPlane;
pub use due_sweeps::McpSweepOutcome;
pub use governance_attachments::AttachRequest;
pub(crate) use governance_attachments::plan_owner_left_autopause;
pub use governance_catalog::{CatalogAuthority, ConnectorRegistration};
pub use governance_proposals::MCP_PROPOSAL_TTL_MS;
pub use intent_digest::CanonicalIntent;
pub use tool_approval_decisions::MCP_APPROVAL_PAGE_LIMIT;
pub use tool_calls::{MCP_APPROVAL_PENDING_TTL_MS, MCP_OPERATION_RETENTION_MS, StartedToolCall};

#[cfg(test)]
mod account_routing_test;
#[cfg(test)]
mod arming_race_test;
#[cfg(test)]
mod call_eligibility_test;
#[cfg(test)]
mod call_fixtures;
#[cfg(test)]
mod catalog_revision_test;
#[cfg(test)]
mod connect_grant_redemption_test;
#[cfg(test)]
mod due_sweeps_test;
#[cfg(test)]
mod governance_policy_test;
#[cfg(test)]
mod governance_test;
#[cfg(test)]
mod person_calls_test;
#[cfg(test)]
mod stored_row_validation_test;
#[cfg(test)]
mod test_fixtures;
#[cfg(test)]
mod test_store;
#[cfg(test)]
pub(crate) use test_store::SqliteCentral;
#[cfg(test)]
mod tool_approval_list_cost_test;
#[cfg(test)]
mod tool_approval_list_test;
#[cfg(test)]
mod tool_arguments_slicing_test;
#[cfg(test)]
mod tool_arguments_test;
#[cfg(test)]
mod tool_calls_test;
