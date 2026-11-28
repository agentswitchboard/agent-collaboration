//! Arguments of the Central-backed tools that change a thread at once.
//!
//! Each is a write: the caller may send its own request ID for a safe resend within 24 hours
//! (R11); without one, the Router mints a fresh one.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_model::{PostText, RequestId};

use crate::link_tool_result::{LinkToolArguments, RemovedField};
use crate::workspace_tools::{SessionId, ThreadId, WorkspaceId};

pub const THREAD_RESOLVE_DESCRIPTION: &str = "Resolve one thread in Central by workspaceId and threadId; reason becomes the closing post, written in the same step. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const THREAD_LEAVE_DESCRIPTION: &str = "Leave one thread in Central by workspaceId and threadId. Leaving neither resolves nor hands over the thread: call thread_resolve first to resolve it. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadResolveArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub thread_id: ThreadId,
    /// Why the thread is resolved; Central writes it as the closing post.
    pub reason: PostText,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for ThreadResolveArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = &[
        ("protocolVersion", RemovedField::ProtocolVersion),
        ("projectId", RemovedField::ProjectQualifier),
        ("project", RemovedField::ProjectQualifier),
        ("actingFor", RemovedField::ActingFor),
    ];
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadLeaveArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub thread_id: ThreadId,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for ThreadLeaveArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = &[
        ("protocolVersion", RemovedField::ProtocolVersion),
        ("projectId", RemovedField::ProjectQualifier),
        ("project", RemovedField::ProjectQualifier),
        ("afterLeave", RemovedField::AfterLeave),
        ("to", RemovedField::AfterLeave),
        ("resolve", RemovedField::AfterLeave),
    ];
}
