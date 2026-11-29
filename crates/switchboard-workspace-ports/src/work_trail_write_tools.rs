//! Arguments of the tool that writes to a project's work log in Central.
//!
//! An entry is written at once and never edited. It may supersede an earlier entry of the same
//! project in the same step, and may name a deliverable of that project.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_model::{
    DeliverableId, ProjectId, RequestId, TrailTag, TrailText, WorkLogCategory, WorkLogEntryId,
};

use crate::link_tool_result::LinkToolArguments;
use crate::workspace_tools::{SessionId, WorkspaceId};
use central_tool_port::RemovedField;

pub const WORK_TRAIL_ADD_DESCRIPTION: &str = "Add one entry to a project's work log in Central by workspaceId and projectId: a decisionAgent (a decision you made), a log line, or a decisionOwner (only a signed-in person may record one). supersedes marks an earlier entry of the same project superseded by this one, in the same step; deliverableId names a deliverable of the same project. It applies at once and is never edited. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkTrailAddArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub body: TrailText,
    pub category: WorkLogCategory,
    /// Free-form tags; none by default.
    #[serde(default)]
    pub tags: Vec<TrailTag>,
    /// An earlier entry of the same project that this one supersedes.
    #[serde(default)]
    pub supersedes: Option<WorkLogEntryId>,
    /// A deliverable of the same project this entry is about.
    #[serde(default)]
    pub deliverable_id: Option<DeliverableId>,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for WorkTrailAddArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = &[
        ("protocolVersion", RemovedField::ProtocolVersion),
        ("actingFor", RemovedField::ActingFor),
    ];
}
