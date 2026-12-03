//! Arguments of the Central-backed tools that add, update, remove and close area backlog items.
//!
//! Each is an immediate write: the caller may send its own request ID for a safe resend within
//! 24 hours (R11); without one, the Router mints a fresh UUIDv7 from the injected clock.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_model::{
    AreaId, BacklogItemId, Description, ItemRef, ReferenceTarget, RequestId, RequiredDescription,
    ResourceName,
};

use crate::link_tool_result::LinkToolArguments;
use crate::reference_write_tools::AllowedReferenceTargetSchema;
use crate::workspace_tools::{SessionId, WorkspaceId};
use crate::workspace_write_tools::WORKSPACE_WRITE_REMOVED_INPUTS;
use central_tool_port::RemovedField;

pub const BACKLOG_ADD_DESCRIPTION: &str = "Add one open backlog item in Central, in an area of a workspace by workspaceId and areaId, with a title and a non-blank description. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const BACKLOG_UPDATE_DESCRIPTION: &str = "Update one open backlog item's title and non-blank description in Central by workspaceId and itemId; closed backlog items cannot be updated. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const BACKLOG_REMOVE_DESCRIPTION: &str = "Remove one backlog item in Central by workspaceId and itemId, along with its references and links. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const BACKLOG_CLOSE_DESCRIPTION: &str = "Close one open backlog item in Central by workspaceId and itemId with a non-blank closing note, and optionally attach a closing reference target link in the same atomic step. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BacklogAddArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub area_id: AreaId,
    pub title: ResourceName,
    /// Non-blank description of the backlog item.
    pub description: RequiredDescription,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for BacklogAddArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BacklogUpdateArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub item_id: BacklogItemId,
    /// The backlog item's title after the update.
    pub title: ResourceName,
    /// Non-blank description of the backlog item after the update.
    pub description: RequiredDescription,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for BacklogUpdateArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BacklogRemoveArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub item_id: BacklogItemId,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for BacklogRemoveArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BacklogCloseArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub item_id: BacklogItemId,
    /// Non-blank note explaining why the backlog item is closed.
    pub note: RequiredDescription,
    /// Optional target item to link from this backlog item as a closing reference.
    #[serde(default)]
    #[schemars(with = "Option<AllowedReferenceTargetSchema>")]
    pub link: Option<ReferenceTarget>,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for BacklogCloseArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}
