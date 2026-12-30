//! The arguments for immediate initiative writes on Central.
use central_tool_port::RemovedField;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_model::{Description, InitiativeId, RequestId, ResourceName, WorkStatus};

use crate::link_tool_result::LinkToolArguments;
use crate::workspace_tools::{ProjectId, SessionId, WorkspaceId};
use crate::workspace_write_tools::WORKSPACE_WRITE_REMOVED_INPUTS;

pub const INITIATIVE_CREATE_DESCRIPTION: &str = "Create an initiative in a workspace with a name and description. Pass your own requestId to resend safely. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InitiativeCreateArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub name: ResourceName,
    pub description: Description,
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for InitiativeCreateArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

pub const INITIATIVE_UPDATE_DESCRIPTION: &str = "Replace the name and description of an initiative. Pass your own requestId to resend safely. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InitiativeUpdateArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub initiative_id: InitiativeId,
    pub name: ResourceName,
    pub description: Description,
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for InitiativeUpdateArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

pub const INITIATIVE_SET_STATUS_DESCRIPTION: &str = "Set an initiative's status to backlog, open, onHold or closed. Close its projects before closing the initiative. Pass your own requestId to resend safely. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InitiativeSetStatusArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub initiative_id: InitiativeId,
    pub status: WorkStatus,
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for InitiativeSetStatusArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

pub const INITIATIVE_SET_PROJECTS_DESCRIPTION: &str = "Replace the initiative's complete project list in the order given. Use distinct projectIds from this workspace or an empty array to clear the list. Pass your own requestId to resend safely. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InitiativeSetProjectsArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub initiative_id: InitiativeId,
    pub project_ids: Vec<ProjectId>,
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for InitiativeSetProjectsArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}
