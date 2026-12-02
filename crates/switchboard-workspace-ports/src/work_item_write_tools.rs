//! Arguments of the Central-backed tools that create deliverables in a project, and create,
//! retitle and set the status of issues in a deliverable.
//!
//! Each is an immediate write: the caller may send its own request ID for a safe resend within
//! 24 hours (R11); without one, the Router mints a fresh UUIDv7 from the injected clock.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_model::{
    DeliverableId, IssueId, IssueTitle, RequestId, ResourceName, WorkStatus,
};

use crate::link_tool_result::LinkToolArguments;
use crate::workspace_tools::{ProjectId, SessionId, WorkspaceId};
use crate::workspace_write_tools::WORKSPACE_WRITE_REMOVED_INPUTS;
use central_tool_port::RemovedField;

pub const DELIVERABLE_CREATE_DESCRIPTION: &str = "Create one deliverable in Central, in a project of a workspace by workspaceId and projectId, with a title. The project must not be closed. A deliverable has no status of its own: it is closed once it has issues and all of them are closed. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const ISSUE_CREATE_DESCRIPTION: &str = "Create one issue in Central, in a deliverable of a workspace by workspaceId and deliverableId, with a title; it starts in backlog. The deliverable's project must not be closed. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const ISSUE_UPDATE_DESCRIPTION: &str = "Retitle one issue in Central by workspaceId and issueId. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const ISSUE_SET_STATUS_DESCRIPTION: &str = "Set one issue's status in Central by workspaceId and issueId: backlog, open, onHold or closed. In a closed project an issue can only be closed. Setting the status it already has changes nothing. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeliverableCreateArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub title: ResourceName,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for DeliverableCreateArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueCreateArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub deliverable_id: DeliverableId,
    pub title: IssueTitle,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for IssueCreateArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueUpdateArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub issue_id: IssueId,
    /// The issue's title after the update.
    pub title: IssueTitle,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for IssueUpdateArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueSetStatusArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub issue_id: IssueId,
    /// backlog, open, onHold or closed.
    pub status: WorkStatus,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for IssueSetStatusArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}
