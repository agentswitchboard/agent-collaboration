//! Arguments of the Central-backed tools that add and remove item references and external links.
//!
//! Each is an immediate write: the caller may send its own request ID for a safe resend within
//! 24 hours (R11); without one, the Router mints a fresh UUIDv7 from the injected clock.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_model::{
    AreaId, BacklogItemId, DeliverableId, InitiativeId, IssueId, PostId, ProjectId, ThreadId,
    WorkLogEntryId,
};
pub use workspace_model::{LinkId, ReferenceId, ReferenceSource, ReferenceTarget, RequestId};

use crate::link_tool_result::LinkToolArguments;
use crate::workspace_tools::{SessionId, WorkspaceId};
use crate::workspace_write_tools::WORKSPACE_WRITE_REMOVED_INPUTS;
use central_tool_port::RemovedField;

/// Schema-only view of the exact nine `ItemRef` variants `ReferenceTarget::try_from` permits.
/// Keeps `workspace-model` untouched while ensuring advertised MCP input schemas reject the six
/// forbidden variants (`workspace`, `reference`, `link`, `threadMember`, `projectRole`,
/// `deliverableRole`).
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    content = "id",
    rename_all = "camelCase",
    deny_unknown_fields
)]
#[schemars(rename = "ReferenceTarget")]
pub(crate) enum AllowedReferenceTargetSchema {
    Area(AreaId),
    Project(ProjectId),
    Initiative(InitiativeId),
    Deliverable(DeliverableId),
    Issue(IssueId),
    Thread(ThreadId),
    Post(PostId),
    WorkLogEntry(WorkLogEntryId),
    BacklogItem(BacklogItemId),
}

pub const REFERENCE_ADD_DESCRIPTION: &str = "Add one typed item reference in Central by workspaceId from an allowed source (initiative, deliverable, thread, post, workLogEntry or backlogItem) to a target item in the same workspace, with optional JSON details. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const REFERENCE_REMOVE_DESCRIPTION: &str = "Remove one item reference in Central by workspaceId and referenceId. Removing an unknown reference is refused. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const REFERENCE_LINK_ADD_DESCRIPTION: &str = "Attach one external URL link in Central by workspaceId to an allowed source item (initiative, deliverable, thread, post, workLogEntry or backlogItem) with url, title, and optional JSON details. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const REFERENCE_LINK_REMOVE_DESCRIPTION: &str = "Remove one external link in Central by workspaceId and linkId. Removing an unknown link is refused. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReferenceAddArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    /// Source item owning the reference.
    pub source: ReferenceSource,
    /// Target item referenced within the same workspace.
    #[schemars(with = "AllowedReferenceTargetSchema")]
    pub target: ReferenceTarget,
    /// Optional structured JSON details stored on the reference.
    #[serde(default)]
    pub details: Option<serde_json::Value>,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for ReferenceAddArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReferenceRemoveArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub reference_id: ReferenceId,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for ReferenceRemoveArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReferenceLinkAddArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    /// Source item owning the external link.
    pub source: ReferenceSource,
    /// External URL to attach.
    pub url: String,
    /// Human-readable title for the external link.
    pub title: String,
    /// Optional structured JSON details stored on the link.
    #[serde(default)]
    pub details: Option<serde_json::Value>,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for ReferenceLinkAddArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReferenceLinkRemoveArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub link_id: LinkId,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for ReferenceLinkRemoveArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}
