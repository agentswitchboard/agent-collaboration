//! Records the MCP control plane shows its callers: catalog, accounts,
//! attachments, grants, rules, proposals, approval cards and the armed
//! dispatch Vault forwards. Non-secret only (D4).

use serde::{Deserialize, Serialize};
use workspace_ids::{MachineId, PersonId, RouterRunId, WorkspaceBotId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    AccountAccessState, AccountCredentialState, AttachmentAlias, AttachmentLoadingMode,
    AttachmentState, AttachmentSubjectPolicy, ConnectorAuthMode, ConnectorState, ConnectorUrl,
    GrantCeilingMode, GrantState, GrantSubjectKind, McpAccountId, McpAttachmentId, McpBackendKind,
    McpCeremonyId, McpConnectorId, McpDispatchLeaseId, McpOperationId, McpPolicyProposalId,
    McpScope, McpSubjectGrantId, McpToolApprovalId, McpToolDescriptors, McpToolName, PinnedHost,
    PolicyProposalState, ToolRuleMode,
};
use workspace_model::workspace_membership::{JoinRequestResolution, JoinRequestState};

/// Who may see and attach a connector (E2 `ConnectorScope`).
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
pub enum ConnectorScope {
    Org {},
    Personal { owner_person_id: PersonId },
    WorkspacePrivate { workspace_id: WorkspaceId },
}

/// A connector's defaults: one mode for tools without a per-tool default.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ConnectorDefaults {
    pub default_mode: ToolRuleMode,
    pub per_tool: std::collections::BTreeMap<McpToolName, ToolRuleMode>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ConnectorView {
    pub connector_id: McpConnectorId,
    pub scope: ConnectorScope,
    pub display_name: String,
    pub endpoint_url: ConnectorUrl,
    pub backend_kind: McpBackendKind,
    pub auth_mode: ConnectorAuthMode,
    pub defaults: ConnectorDefaults,
    pub org_hard_ceiling: Option<ToolRuleMode>,
    pub tools: McpToolDescriptors,
    pub tool_schema_revision: i64,
    pub catalog_revision: i64,
    pub state: ConnectorState,
}

/// Whose upstream identity an account is (E4 `AccountOwnership`).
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
pub enum AccountOwnership {
    OrgShared {},
    PersonalOwnerOnly { owner_person_id: PersonId },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct AccountView {
    pub account_id: McpAccountId,
    pub connector_id: McpConnectorId,
    pub ownership: AccountOwnership,
    pub provider_subject: Option<String>,
    pub granted_scopes: Vec<McpScope>,
    pub pinned_hosts: Vec<PinnedHost>,
    pub access_state: AccountAccessState,
    pub credential_state: AccountCredentialState,
    pub account_generation: i64,
}

/// How a workspace attachment binds credentials (E3).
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
pub enum AttachmentBinding {
    NoAuth {},
    OrgShared {
        account_id: McpAccountId,
    },
    /// Enabled by a Workspace Manager; only `owner_person_id` binds an account
    /// to it or loosens its default (D12).
    PersonalOwnerOnly {
        owner_person_id: PersonId,
        account_id: Option<McpAccountId>,
        owner_personal_default: ToolRuleMode,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct AttachmentView {
    pub attachment_id: McpAttachmentId,
    pub workspace_id: WorkspaceId,
    pub connector_id: McpConnectorId,
    pub binding: AttachmentBinding,
    pub workspace_manager_ceiling: ToolRuleMode,
    pub subject_policy: AttachmentSubjectPolicy,
    pub alias: AttachmentAlias,
    pub loading_mode: AttachmentLoadingMode,
    pub state: AttachmentState,
    pub attachment_revision: i64,
    pub workspace_policy_revision: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct SubjectGrantView {
    pub grant_id: McpSubjectGrantId,
    pub attachment_id: McpAttachmentId,
    pub subject_kind: GrantSubjectKind,
    pub subject_id: String,
    pub ceiling: GrantCeilingMode,
    pub state: GrantState,
}

/// One exact-tool rule as a proposal states it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "source",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum ToolRuleSetting {
    /// Follow the connector default (or the owner's personal default).
    Inherit {},
    Explicit {
        mode: ToolRuleMode,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ToolRuleView {
    pub tool_name: McpToolName,
    pub setting: ToolRuleSetting,
    pub reviewed_tool_schema_revision: i64,
}

/// One tool's change inside a policy proposal, computed by Central.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ToolRuleChange {
    pub tool_name: McpToolName,
    pub before: Option<ToolRuleView>,
    pub after: ToolRuleView,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct PolicyProposalView {
    pub proposal_id: McpPolicyProposalId,
    pub workspace_id: WorkspaceId,
    pub attachment_id: McpAttachmentId,
    pub created_by_person_id: PersonId,
    pub expected_policy_revision: i64,
    pub expected_catalog_revision: i64,
    pub expected_attachment_revision: i64,
    pub changes: Vec<ToolRuleChange>,
    pub state: PolicyProposalState,
    pub expires_at: Timestamp,
}

/// Who made one tool call, as Central verified it. A Workspace Bot has no
/// person: its approval carries no requester person (D11).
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
pub enum McpCallerProvenance {
    MachineSession {
        central_session_id: workspace_ids::CentralSessionId,
        machine_id: MachineId,
        router_run_id: Option<RouterRunId>,
    },
    PersonOauth {
        person_id: PersonId,
    },
    WorkspaceBot {
        bot_id: WorkspaceBotId,
    },
}

/// One `mcp_tool_call` approval card on `/approvals`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct McpToolApprovalCard {
    pub approval_id: McpToolApprovalId,
    pub operation_id: McpOperationId,
    pub workspace_id: WorkspaceId,
    pub caller: McpCallerProvenance,
    pub attachment_id: McpAttachmentId,
    pub alias: AttachmentAlias,
    pub tool_name: McpToolName,
    pub account_id: Option<McpAccountId>,
    pub intent_digest: String,
    /// The personal account's owner, who alone may decide it (F-35).
    pub required_approver_person_id: Option<PersonId>,
    pub state: JoinRequestState,
    pub resolution_reason: Option<JoinRequestResolution>,
    pub decided_by_person_id: Option<PersonId>,
    pub decided_at: Option<Timestamp>,
    pub consumed_at: Option<Timestamp>,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
}

/// The canonical payload Central returns when it arms an operation; Vault
/// recomputes `intent_digest` from it and refuses any difference.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArmedDispatch {
    pub org_id: fleet_identity_protocol::OrganizationId,
    pub workspace_id: WorkspaceId,
    pub operation_id: McpOperationId,
    pub dispatch_lease_id: McpDispatchLeaseId,
    pub armed_deadline: Timestamp,
    pub attachment_id: McpAttachmentId,
    pub account_id: Option<McpAccountId>,
    pub account_generation: i64,
    pub connector_url: ConnectorUrl,
    pub tool_name: McpToolName,
    pub canonical_arguments: serde_json::Value,
    pub backend_kind: McpBackendKind,
    pub intent_digest: String,
    pub allowed_hosts: Vec<PinnedHost>,
}

/// One tool exposed through the workspace endpoint as `<alias>__<tool>`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExposedTool {
    pub exposed_name: String,
    pub attachment_id: McpAttachmentId,
    pub tool_name: McpToolName,
    pub input_schema: serde_json::Value,
    pub loading_mode: AttachmentLoadingMode,
}

/// What Central asks Vault to prepare for one connect ceremony.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct PreparedCeremony {
    pub account_id: McpAccountId,
    pub ceremony_id: McpCeremonyId,
    pub expected_prior_generation: i64,
    pub target_generation: i64,
}
