//! Arguments of the Central-backed tools that grant and release project and deliverable roles.
//!
//! Each is an immediate write: the caller may send its own request ID for a safe resend within
//! 24 hours (R11); without one, the Router mints a fresh UUIDv7 from the injected clock.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_model::{ActorRef, DeliverableId, DeliverableRole, ProjectRole, RequestId};

use crate::link_tool_result::LinkToolArguments;
use crate::workspace_tools::{ProjectId, SessionId, WorkspaceId};
use crate::workspace_write_tools::WORKSPACE_WRITE_REMOVED_INPUTS;
use central_tool_port::RemovedField;

pub const ROLE_PROJECT_GRANT_DESCRIPTION: &str = "Grant a project role (lead or advisor) in Central by workspaceId and projectId to holder. Anyone may grant lead to take or transfer leadership; granting advisor requires the project's lead. Re-granting the active holder changes nothing. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const ROLE_PROJECT_RELEASE_DESCRIPTION: &str = "Release a project role (advisor) in Central by workspaceId and projectId; requires the project's lead. Releasing lead is refused because a project always needs a lead—grant lead to a replacement instead. Releasing an unheld role changes nothing. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const ROLE_DELIVERABLE_GRANT_DESCRIPTION: &str = "Grant a deliverable role (implementer, verifier or reviewer) in Central by workspaceId and deliverableId to holder; requires the deliverable's project lead. Re-granting the active holder changes nothing. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const ROLE_DELIVERABLE_RELEASE_DESCRIPTION: &str = "Release a deliverable role (implementer, verifier or reviewer) in Central by workspaceId and deliverableId; requires the deliverable's project lead. Releasing an unheld role changes nothing. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoleProjectGrantArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    /// Project role to grant: lead or advisor.
    pub role: ProjectRole,
    /// Who receives the project role.
    pub holder: ActorRef,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for RoleProjectGrantArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoleProjectReleaseArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    /// Project role to release: lead or advisor (Central refuses releasing lead).
    pub role: ProjectRole,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for RoleProjectReleaseArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoleDeliverableGrantArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub deliverable_id: DeliverableId,
    /// Deliverable role to grant: implementer, verifier or reviewer.
    pub role: DeliverableRole,
    /// Who receives the deliverable role.
    pub holder: ActorRef,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for RoleDeliverableGrantArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoleDeliverableReleaseArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub deliverable_id: DeliverableId,
    /// Deliverable role to release: implementer, verifier or reviewer.
    pub role: DeliverableRole,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for RoleDeliverableReleaseArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}
