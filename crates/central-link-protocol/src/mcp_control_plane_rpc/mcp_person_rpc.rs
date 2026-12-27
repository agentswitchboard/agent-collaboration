//! The signed-in Person's `/ws/web` MCP calls: catalog, connect, attach,
//! grants, policy proposals (preview -> confirm) and one-call tool approvals.
//! Only a person decides a tool approval in v1; no session, bot or pass-on
//! reaches these calls (D7, D11).

use super::mcp_views::{
    AccountOwnership, AccountView, AttachmentView, ConnectorDefaults, ConnectorScope,
    ConnectorView, McpToolApprovalCard, PolicyProposalView, PreparedCeremony, SubjectGrantView,
    ToolRuleSetting, ToolRuleView,
};
use approval_request_protocol::ApprovalListFilter;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{IndependentReplyRpc, Rpc};
use serde::{Deserialize, Serialize};
use workspace_ids::{PersonId, RequestId, WorkspaceId};
use workspace_model::mcp_control_plane::{
    AttachmentAlias, AttachmentLoadingMode, AttachmentState, AttachmentSubjectPolicy,
    ConnectorAuthMode, ConnectorUrl, GrantCeilingMode, GrantState, GrantSubjectKind, McpAccountId,
    McpAttachmentId, McpBackendKind, McpConnectorId, McpPolicyProposalId, McpToolApprovalId,
    McpToolDescriptors, McpToolName, ToolRuleMode,
};

/// The Person link call that carries [`McpPersonOp`].
pub struct McpPersonRpc;

impl IndependentReplyRpc for McpPersonRpc {}

impl Rpc for McpPersonRpc {
    type Target = OrganizationId;
    type Request = McpPersonOp;
    type Reply = Box<McpPersonReply>;
}

/// Maximum UTF-8 bytes of stored argument JSON returned in one
/// `readMcpToolArguments` reply part (128 KiB).
///
/// Reason: in the worst case (only control characters, each encoded as
/// `\u00XX`), JSON string encoding expands the stored text 6x to 786,432 bytes,
/// which with ~360 bytes of reply framing still fits `LINK_MAX_EGRESS_TEXT_BYTES`
/// (1,048,562 bytes) with over 261 KiB of headroom, fits nearly every call in
/// one part, and exceeds the 4-byte maximum UTF-8 character width so every part
/// strictly advances.
pub const MCP_TOOL_ARGUMENTS_PART_MAX_BYTES: usize = 128 * 1024;

/// Stored arguments JSON of one tool approval, read in UTF-8 byte parts.
///
/// For the page: `fromByte`, `nextByte`, and `totalBytes` count UTF-8 bytes,
/// not JavaScript UTF-16 `string.length`. Hand `nextByte` back verbatim on the
/// next call, stop at `null`, and join the `text` parts directly. On any
/// failure between parts (`expired`, `notPermitted`, `notFound`, reconnect or
/// disconnect), discard all buffered parts: never show half a text as whole and
/// keep Allow off.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum McpToolArguments {
    /// One non-empty UTF-8 slice of the stored JSON text.
    Part {
        text: String,
        /// UTF-8 byte offset where `text` starts.
        from_byte: u32,
        /// UTF-8 byte offset to pass next, or `null` at the end.
        next_byte: Option<u32>,
        /// Total UTF-8 byte length of the stored text.
        total_bytes: u32,
    },
    /// Central keeps the stored argument text no longer.
    Expired {},
}

/// How a new attachment binds credentials.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum AttachmentBindingRequest {
    NoAuth {},
    OrgShared {
        account_id: McpAccountId,
    },
    /// Enable a personal integration for one member; only that member binds
    /// their own account to it.
    PersonalOwnerOnly {
        owner_person_id: PersonId,
    },
}

/// Approve or decline one tool call.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum McpToolApprovalDecision {
    Approve,
    Decline,
}

/// One requested rule for one exact tool.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct RequestedToolRule {
    pub tool_name: McpToolName,
    pub setting: ToolRuleSetting,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum McpPersonOp {
    RegisterConnector {
        operation_id: RequestId,
        scope: ConnectorScope,
        display_name: String,
        endpoint_url: ConnectorUrl,
        backend_kind: McpBackendKind,
        auth_mode: ConnectorAuthMode,
        defaults: ConnectorDefaults,
        org_hard_ceiling: Option<ToolRuleMode>,
        tools: McpToolDescriptors,
    },
    /// Record the upstream's current tools. A changed or new tool bumps its
    /// schema revision and fails closed until each workspace reviews it.
    UpdateConnectorTools {
        operation_id: RequestId,
        connector_id: McpConnectorId,
        expected_catalog_revision: i64,
        tools: McpToolDescriptors,
    },
    /// Connectors the caller may see, optionally only those attachable to one
    /// workspace.
    ListConnectors {
        workspace_id: Option<WorkspaceId>,
    },
    /// Start a connect (or reconnect) ceremony and return what Vault seals.
    StartAccountConnect {
        operation_id: RequestId,
        connect_grant_token: String,
        connector_id: McpConnectorId,
        ownership: AccountOwnership,
        reconnect_account_id: Option<McpAccountId>,
    },
    DisconnectAccount {
        operation_id: RequestId,
        account_id: McpAccountId,
    },
    ListAccounts {},
    AttachConnector {
        operation_id: RequestId,
        workspace_id: WorkspaceId,
        connector_id: McpConnectorId,
        binding: AttachmentBindingRequest,
        alias: AttachmentAlias,
        workspace_manager_ceiling: ToolRuleMode,
        subject_policy: AttachmentSubjectPolicy,
        loading_mode: AttachmentLoadingMode,
    },
    BindPersonalAccount {
        operation_id: RequestId,
        attachment_id: McpAttachmentId,
        account_id: McpAccountId,
    },
    SetAttachmentCeiling {
        operation_id: RequestId,
        attachment_id: McpAttachmentId,
        workspace_manager_ceiling: ToolRuleMode,
    },
    SetOwnerPersonalDefault {
        operation_id: RequestId,
        attachment_id: McpAttachmentId,
        owner_personal_default: ToolRuleMode,
    },
    SetAttachmentState {
        operation_id: RequestId,
        attachment_id: McpAttachmentId,
        state: AttachmentState,
    },
    SetSubjectGrant {
        operation_id: RequestId,
        attachment_id: McpAttachmentId,
        subject_kind: GrantSubjectKind,
        subject_id: String,
        ceiling: GrantCeilingMode,
        state: GrantState,
    },
    /// Preview a standing policy change; Central pins the revision vector.
    PreviewPolicyChange {
        operation_id: RequestId,
        attachment_id: McpAttachmentId,
        rules: Vec<RequestedToolRule>,
    },
    ConfirmPolicyProposal {
        operation_id: RequestId,
        proposal_id: McpPolicyProposalId,
    },
    ReadWorkspaceMcp {
        workspace_id: WorkspaceId,
    },
    /// Pending and recent tool approvals the caller may decide, newest first by
    /// `approvalId`. `filter` is required (`waiting` = pending rows whose
    /// expiry has not passed; `all` = every state). `cursor` is the last shown
    /// `approvalId` (exclusive).
    ListMcpToolApprovals {
        workspace_id: Option<WorkspaceId>,
        filter: ApprovalListFilter,
        cursor: Option<McpToolApprovalId>,
        limit: u16,
    },
    ReadMcpToolApproval {
        approval_id: McpToolApprovalId,
    },
    /// Read one UTF-8 byte part of a tool approval's stored arguments JSON.
    /// Start at `fromByte = 0`, pass each `nextByte` back verbatim, and stop at `null`.
    ReadMcpToolArguments {
        approval_id: McpToolApprovalId,
        from_byte: u32,
    },
    DecideMcpToolApproval {
        operation_id: RequestId,
        approval_id: McpToolApprovalId,
        decision: McpToolApprovalDecision,
    },
}

impl McpPersonOp {
    /// The refusal for a `startAccountConnect` sent without its grant. It names
    /// the field to send and echoes nothing from the frame.
    pub const MISSING_CONNECT_GRANT: &'static str =
        "startAccountConnect requires connectGrantToken";

    /// Whether a link frame that failed to decode is an `mcpPerson`
    /// `startAccountConnect` call whose body omits `connectGrantToken`, so the
    /// refusal can say what to send. The old form is still refused.
    #[must_use]
    pub fn frame_omits_connect_grant(frame_text: &str) -> bool {
        let Ok(frame) = serde_json::from_str::<serde_json::Value>(frame_text) else {
            return false;
        };
        let text_at = |path| frame.pointer(path).and_then(serde_json::Value::as_str);
        text_at("/kind") == Some("callCentral")
            && text_at("/request/call") == Some("mcpPerson")
            && text_at("/request/envelope/body/operation") == Some("startAccountConnect")
            && frame
                .pointer("/request/envelope/body/connectGrantToken")
                .is_none()
    }

    /// Whether the call writes Central state (and so runs in the central
    /// turn and answers nothing when its commit may have happened).
    #[must_use]
    pub const fn mutates(&self) -> bool {
        match self {
            Self::ListConnectors { .. }
            | Self::ListAccounts {}
            | Self::ReadWorkspaceMcp { .. }
            | Self::ListMcpToolApprovals { .. }
            | Self::ReadMcpToolApproval { .. }
            | Self::ReadMcpToolArguments { .. } => false,
            Self::RegisterConnector { .. }
            | Self::UpdateConnectorTools { .. }
            | Self::StartAccountConnect { .. }
            | Self::DisconnectAccount { .. }
            | Self::AttachConnector { .. }
            | Self::BindPersonalAccount { .. }
            | Self::SetAttachmentCeiling { .. }
            | Self::SetOwnerPersonalDefault { .. }
            | Self::SetAttachmentState { .. }
            | Self::SetSubjectGrant { .. }
            | Self::PreviewPolicyChange { .. }
            | Self::ConfirmPolicyProposal { .. }
            | Self::DecideMcpToolApproval { .. } => true,
        }
    }

    /// The operation id a write is retained and replayed under; reads have
    /// none.
    #[must_use]
    pub const fn operation_id(&self) -> Option<&RequestId> {
        match self {
            Self::ListConnectors { .. }
            | Self::ListAccounts {}
            | Self::ReadWorkspaceMcp { .. }
            | Self::ListMcpToolApprovals { .. }
            | Self::ReadMcpToolApproval { .. }
            | Self::ReadMcpToolArguments { .. } => None,
            Self::RegisterConnector { operation_id, .. }
            | Self::UpdateConnectorTools { operation_id, .. }
            | Self::StartAccountConnect { operation_id, .. }
            | Self::DisconnectAccount { operation_id, .. }
            | Self::AttachConnector { operation_id, .. }
            | Self::BindPersonalAccount { operation_id, .. }
            | Self::SetAttachmentCeiling { operation_id, .. }
            | Self::SetOwnerPersonalDefault { operation_id, .. }
            | Self::SetAttachmentState { operation_id, .. }
            | Self::SetSubjectGrant { operation_id, .. }
            | Self::PreviewPolicyChange { operation_id, .. }
            | Self::ConfirmPolicyProposal { operation_id, .. }
            | Self::DecideMcpToolApproval { operation_id, .. } => Some(operation_id),
        }
    }
}

/// One attachment with its grants and rules.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct WorkspaceAttachmentPolicy {
    pub attachment: AttachmentView,
    pub grants: Vec<SubjectGrantView>,
    pub rules: Vec<ToolRuleView>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum McpPersonReply {
    Connector {
        connector: Box<ConnectorView>,
    },
    Connectors {
        connectors: Vec<ConnectorView>,
    },
    CeremonyPrepared {
        ceremony: PreparedCeremony,
    },
    Account {
        account: AccountView,
    },
    Accounts {
        accounts: Vec<AccountView>,
    },
    Attachment {
        attachment: AttachmentView,
    },
    SubjectGrant {
        grant: SubjectGrantView,
    },
    Proposal {
        proposal: PolicyProposalView,
    },
    WorkspaceMcp {
        attachments: Vec<WorkspaceAttachmentPolicy>,
    },
    Approvals {
        approvals: Vec<McpToolApprovalCard>,
        next: Option<McpToolApprovalId>,
    },
    Approval {
        approval: Box<McpToolApprovalCard>,
    },
    ToolArguments {
        arguments: McpToolArguments,
    },
    Refused {
        reason: McpPersonRefusal,
    },
}

/// Why Central refused a person's MCP call.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum McpPersonRefusal {
    /// The caller may not do this (role, F-35 owner pin, or D12 split).
    NotPermitted,
    NotFound,
    /// Another active attachment already uses the alias or binding.
    Conflict,
    /// A revision the request names moved: nothing changed.
    StaleRevision,
    /// `auto_decide` is reserved for DEL-MP-4 and refused in v1.
    ModeNotAvailable,
    /// The binding, scope or account does not fit the connector.
    InvalidBinding,
    AlreadyTerminal,
    OperationConflict,
    InvalidConnectGrant,
    ConnectGrantUnavailable,
    InvalidRequest,
    /// `fromByte` is at or past the end of the stored text, or inside a UTF-8 character.
    InvalidPosition,
}
