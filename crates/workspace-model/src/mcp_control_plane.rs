#![forbid(unsafe_code)]
//! The non-secret MCP control-plane vocabulary Central stores and serves
//! (`switchboard-mcp-portal` E2–E8; D8, D10–D15). Closed codes have one wire
//! and one stored spelling; values are validated where they enter.

mod mcp_codes;
mod mcp_values;

pub use mcp_codes::{
    AccountAccessState, AccountCredentialState, AccountOwnershipKind, AttachmentBindingKind,
    AttachmentLoadingMode, AttachmentState, AttachmentSubjectPolicy, ConnectorAuthMode,
    ConnectorScopeKind, ConnectorState, GrantCeilingMode, GrantState, GrantSubjectKind,
    McpAmbiguousReason, McpAuditActorKind, McpAuditOutcome, McpBackendKind, McpCallerKind,
    McpNotDispatchedReason, McpOperationStateKind, OperationKeySource, PermissionActorKind,
    PermissionChangeKind, PolicyProposalState, RuleOverrideSource, ToolRuleMode,
};
pub use mcp_values::{
    ATTACHMENT_ALIAS_MAX_CHARACTERS, AttachmentAlias, CONNECTOR_URL_MAX_BYTES, ConnectorUrl,
    EXPOSED_TOOL_SEPARATOR, InvalidMcpValue, MCP_TOOL_NAME_MAX_BYTES, McpScope, McpToolDescriptor,
    McpToolDescriptors, McpToolName, PinnedHost,
};
pub use workspace_ids::{
    McpAccountId, McpAttachmentId, McpAuditEventId, McpCeremonyId, McpConnectorId,
    McpDispatchLeaseId, McpOperationId, McpPermissionEventId, McpPolicyProposalId,
    McpSubjectGrantId, McpToolApprovalId, McpToolRuleId,
};
