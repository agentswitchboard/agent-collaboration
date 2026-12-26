//! The private `x-central-entry: private-mcp-portal` calls the Dispatch & Vault
//! Worker makes on `CentralObject` (`switchboard-mcp-portal` M2). Each call
//! carries exactly the credential its kind needs, so a wrong credential is
//! unrepresentable: `ListTools` and `EvaluateAndStart` carry the caller's raw
//! Stage 1 JWT (Central re-verifies it), `PollDecision` carries only the
//! operation-bound `centralPollToken`, `SettleOperation` only the dispatch
//! lease, and the account sagas are fenced by their ceremony and generation.

use super::mcp_views::{ArmedDispatch, ExposedTool};
use serde::{Deserialize, Serialize};
use workspace_ids::{RequestId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    AccountCredentialState, McpAccountId, McpCeremonyId, McpDispatchLeaseId,
    McpNotDispatchedReason, McpOperationId, McpScope, McpToolApprovalId, PinnedHost,
};

/// The private route a portal call is posted to, on the link Worker and on
/// the organization's `CentralObject`.
pub const MCP_PORTAL_ROUTE: &str = "/internal/mcp-portal";

/// The `x-central-entry` value only the private link entry sets on a portal
/// call it forwards; the object refuses a portal call without it.
pub const PRIVATE_MCP_PORTAL_ENTRY: &str = "private-mcp-portal";

/// One portal call addressed to one organization's `CentralObject`. Vault
/// derives the organization from what it verified; Central refuses a body
/// whose organization is not the object's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpPortalRequest {
    pub organization_id: fleet_identity_protocol::OrganizationId,
    pub call: McpPortalOp,
}

/// One private portal call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum McpPortalOp {
    /// The tools this caller may see in the workspace, as `<alias>__<tool>`.
    ListTools {
        caller_token: String,
        workspace_id: WorkspaceId,
    },
    /// Evaluate one tool call and start its operation. A Router or Mac shim
    /// sends its UUIDv7 envelope `operationKey`; a stock client sends none.
    EvaluateAndStart {
        caller_token: String,
        workspace_id: WorkspaceId,
        exposed_tool_name: String,
        arguments: serde_json::Value,
        operation_key: Option<RequestId>,
    },
    /// Continue waiting on a pending operation past the JWT's expiry.
    PollDecision {
        operation_id: McpOperationId,
        central_poll_token: String,
    },
    /// Report how an armed dispatch ended.
    SettleOperation {
        operation_id: McpOperationId,
        dispatch_lease_id: McpDispatchLeaseId,
        outcome: McpSettleOutcome,
    },
    /// Vault's conditional activation of one ceremony (F03).
    ActivateAccount {
        account_id: McpAccountId,
        ceremony_id: McpCeremonyId,
        expected_prior_generation: i64,
        target_generation: i64,
        provider_subject: String,
        granted_scopes: Vec<McpScope>,
        pinned_hosts: Vec<PinnedHost>,
    },
    /// Vault purged the credential at the disconnect generation.
    CompleteDisconnect {
        account_id: McpAccountId,
        disconnect_generation: i64,
    },
    /// Vault's token health projection for one generation.
    ProjectCredentialHealth {
        account_id: McpAccountId,
        account_generation: i64,
        credential_state: AccountCredentialState,
    },
}

/// How Vault's dispatch ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum McpSettleOutcome {
    Completed { result: serde_json::Value },
    Ambiguous { reason: McpSettledAmbiguity },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum McpSettledAmbiguity {
    VaultFetchTimeout,
    PortalDropped,
    NetworkError,
}

/// The answer to one portal call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum McpPortalReply {
    Tools {
        tools: Vec<ExposedTool>,
    },
    /// Armed: Vault may dispatch exactly this payload once.
    Armed {
        dispatch: Box<ArmedDispatch>,
    },
    /// The caller can poll this operation with the token.
    Pending {
        operation_id: McpOperationId,
        approval_id: McpToolApprovalId,
        central_poll_token: String,
        /// Poll until this deadline. The person's deadline to answer is separate.
        expires_at: Timestamp,
    },
    /// The operation already completed: its bounded result (Router reconnect).
    Completed {
        operation_id: McpOperationId,
        result_json: serde_json::Value,
    },
    /// It may have reached upstream; it is never retried.
    Ambiguous {
        operation_id: McpOperationId,
    },
    /// It never reached Vault.
    NotDispatched {
        operation_id: McpOperationId,
        reason: McpNotDispatchedReason,
    },
    Settled {
        operation_id: McpOperationId,
    },
    AccountActivated {
        account_id: McpAccountId,
        account_generation: i64,
        already_activated: bool,
    },
    DisconnectCompleted {
        account_id: McpAccountId,
    },
    CredentialHealthProjected {
        account_id: McpAccountId,
    },
    Refused {
        reason: McpPortalRefusal,
    },
}

/// Why Central refused a portal call. None of these created an approval or
/// armed anything.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum McpPortalRefusal {
    /// The JWT did not verify, named another audience, organization or
    /// workspace, or expired.
    Unauthenticated,
    /// The caller does not belong to the workspace now, or lacks a grant.
    NotPermitted,
    /// No attachment exposes that tool to this caller.
    UnknownTool,
    /// Policy denies the tool (deny rule, unreviewed or changed schema).
    Denied,
    /// The account is not connected, lacks a scope, or needs reauth.
    AccountUnavailable,
    /// A transient credential problem: retry later.
    RetryableUnavailable,
    /// The same operation key with a different intent.
    OperationConflict,
    /// The approval was already consumed (replay or lost race).
    AlreadyConsumed,
    /// An admission revision moved, or the session or allowance ended, after
    /// the approval: nothing armed.
    StaleAdmission,
    /// A settle after the operation ended ambiguous.
    AlreadyAmbiguous,
    /// A poll token or lease that does not match the operation.
    WrongToken,
    OperationNotFound,
    /// A settle past the armed deadline, or for an operation not armed.
    NotArmed,
    ResultTooLarge,
    /// A ceremony Central no longer authorizes; Vault drops its staged tokens.
    StaleOrCancelledCeremony,
    StaleDisconnectCompletion,
    AccountNotFound,
    InvalidArguments,
}
