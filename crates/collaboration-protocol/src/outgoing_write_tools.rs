//! The caller's own outgoing writes: what became of one (`request_status`, #16), and the
//! posts still on their way that the caller's own thread reads list beside Central's answer.
//!
//! Only the session that made a write can see it here; another session asking about the same
//! request ID is told it is not found.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_model::{ChangePosition, PostId, PostText, RequestId, Timestamp};

pub use crate::link_tool_result::OwnPendingPosts;
use crate::link_tool_result::{LinkToolArguments, RemovedField};
pub use crate::message_tools::MessageWriteRefusal;
pub use crate::outgoing_write_status::{
    PendingPostState, PendingThreadPost, RequestEndReason, RequestStatus,
};
use crate::workspace_tools::{SessionId, WorkspaceId};

pub const REQUEST_STATUS_DESCRIPTION: &str = "What became of one of your own writes, by its requestId: still in this Mac's outbox, sent, answered by Central, refused, or ended unsent or unconfirmed after 15 minutes. Pass workspaceId for a workspace write such as thread_post, thread_resolve or thread_leave; omit it for a direct message. Another session's request reads as not found. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestStatusArguments {
    pub caller_session_id: SessionId,
    pub request_id: RequestId,
    /// The workspace a workspace write went to; none for an organization write such as a
    /// direct message.
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

impl LinkToolArguments for RequestStatusArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = &[
        ("protocolVersion", RemovedField::ProtocolVersion),
        ("actingFor", RemovedField::ActingFor),
    ];
}
