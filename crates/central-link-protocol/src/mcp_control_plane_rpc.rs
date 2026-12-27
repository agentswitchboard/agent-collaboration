//! Wire contracts of Central's MCP control plane (`switchboard-mcp-portal`
//! DEL-MP-1a): the private portal entry Vault calls, and the signed-in
//! Person's `/ws/web` calls. Closed unions refuse unknown fields; JSON
//! payloads (tool arguments and results) stay JSON values.

mod mcp_person_rpc;
mod mcp_portal_rpc;
mod mcp_views;

pub use approval_request_protocol::ApprovalListFilter;
pub use mcp_person_rpc::{
    AttachmentBindingRequest, MCP_TOOL_ARGUMENTS_PART_MAX_BYTES, McpPersonOp, McpPersonRefusal,
    McpPersonReply, McpPersonRpc, McpToolApprovalDecision, McpToolArguments, RequestedToolRule,
    WorkspaceAttachmentPolicy,
};
pub use mcp_portal_rpc::{
    MCP_PORTAL_ROUTE, McpPortalOp, McpPortalRefusal, McpPortalReply, McpPortalRequest,
    McpSettleOutcome, McpSettledAmbiguity, PRIVATE_MCP_PORTAL_ENTRY,
};
pub use mcp_views::{
    AccountOwnership, AccountView, ArmedDispatch, AttachmentBinding, AttachmentView,
    ConnectorDefaults, ConnectorScope, ConnectorView, ExposedTool, McpCallerProvenance,
    McpToolApprovalCard, PolicyProposalView, PreparedCeremony, SubjectGrantView, ToolRuleChange,
    ToolRuleSetting, ToolRuleView,
};

#[cfg(test)]
#[path = "mcp_control_plane_rpc_test.rs"]
mod tests;
