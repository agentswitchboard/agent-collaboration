//! Arguments of the Central-backed tools that create, update and archive areas and projects in
//! a workspace.
//!
//! Each is an immediate write: the caller may send its own request ID for a safe resend within
//! 24 hours (R11); without one, the Router mints a fresh UUIDv7 from the injected clock.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_model::{
    ActorRef, AreaId, Description, RequestId, RequiredDescription, ResourceName, WorkStatus,
};

use crate::link_tool_result::LinkToolArguments;
use crate::workspace_tools::{ProjectId, SessionId, WorkspaceId};
use central_tool_port::RemovedField;

pub const AREA_CREATE_DESCRIPTION: &str = "Create one area in Central, in a workspace by workspaceId, with a name and a non-blank description. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const PROJECT_CREATE_DESCRIPTION: &str = "Create one project in Central, in an area of a workspace by workspaceId and areaId, with a title, a non-blank description, and an optional lead (the calling session by default). Find the areaId with area_list. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const AREA_UPDATE_DESCRIPTION: &str = "Rename one area in Central by workspaceId and areaId. A description replaces the area's own and must not be blank; without one the description stays as it is. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const AREA_ARCHIVE_DESCRIPTION: &str = "Archive one area in Central by workspaceId and areaId; area_list then lists it only with includeArchived. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const PROJECT_UPDATE_DESCRIPTION: &str = "Retitle one project in Central by workspaceId and projectId. A description replaces the project's own and must not be blank; without one the description stays as it is. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const PROJECT_SET_STATUS_DESCRIPTION: &str = "Set one project's status in Central by workspaceId and projectId: backlog, open, onHold or closed. Closing it needs each of its deliverables closed, which a deliverable is once all its issues are closed. Setting the status it already has changes nothing. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";

/// The removed inputs every area, project, deliverable and issue write shares.
pub(crate) const WORKSPACE_WRITE_REMOVED_INPUTS: &[(&str, RemovedField)] = &[
    ("protocolVersion", RemovedField::ProtocolVersion),
    ("actingFor", RemovedField::ActingFor),
];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AreaCreateArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub name: ResourceName,
    /// Non-blank description of the area.
    pub description: RequiredDescription,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for AreaCreateArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCreateArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub area_id: AreaId,
    pub title: ResourceName,
    /// Non-blank description of the project.
    pub description: RequiredDescription,
    /// Who leads the project; the calling session by default.
    #[serde(default)]
    pub lead: Option<ActorRef>,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for ProjectCreateArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AreaUpdateArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub area_id: AreaId,
    /// The area's name after the update.
    pub name: ResourceName,
    /// A non-blank description that replaces the area's own; without one it stays as it is.
    #[serde(default)]
    pub description: Option<RequiredDescription>,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for AreaUpdateArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AreaArchiveArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub area_id: AreaId,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for AreaArchiveArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectUpdateArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    /// The project's title after the update.
    pub title: ResourceName,
    /// A non-blank description that replaces the project's own; without one it stays as it is.
    #[serde(default)]
    pub description: Option<RequiredDescription>,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for ProjectUpdateArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectSetStatusArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    /// backlog, open, onHold or closed.
    pub status: WorkStatus,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for ProjectSetStatusArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}
