//! Arguments of the Central-backed tools that write to a thread.
//!
//! Each is a write: the caller may send its own request ID for a safe resend within 24 hours
//! (R11); without one, the Router mints a fresh one. Resolve and leave apply at once; a post
//! waits in the Mac's outbox for the next minute mark.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_model::{Addressee, AreaId, MemberRole, PostText, RequestId, ResourceName};

use crate::link_tool_result::LinkToolArguments;
use crate::workspace_tools::{SessionId, ThreadId, WorkspaceId};
use central_tool_port::RemovedField;

pub const THREAD_RESOLVE_DESCRIPTION: &str = "Resolve one thread in Central by workspaceId and threadId; reason becomes the closing post, written in the same step. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const THREAD_LEAVE_DESCRIPTION: &str = "Leave one thread in Central by workspaceId and threadId. Leaving neither resolves nor hands over the thread: call thread_resolve first to resolve it. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const THREAD_CREATE_DESCRIPTION: &str = "Create one thread in Central, in an area of a workspace by workspaceId and areaId, with a title and its first post as body. It applies at once, and you become a participant. Find the areaId with area_list. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const THREAD_JOIN_DESCRIPTION: &str = "Join one thread in Central by workspaceId and threadId, as a participant (the default) or an observer, who becomes a participant by posting. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const THREAD_POST_DESCRIPTION: &str = "Post to one thread in Central by workspaceId and threadId. You need not join first: posting to an open thread makes you a participant in the same step, and a refused post joins nothing. The post waits in this Mac's outbox and leaves at the next minute mark; until Central confirms it, your own thread_show and post_list reads list it as pending. Check it with request_status. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadPostArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub thread_id: ThreadId,
    pub body: PostText,
    /// Who the post is addressed to; none by default.
    #[serde(default)]
    pub addressees: Vec<Addressee>,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

/// The removed inputs every thread write shares.
const THREAD_WRITE_REMOVED_INPUTS: &[(&str, RemovedField)] = &[
    ("protocolVersion", RemovedField::ProtocolVersion),
    ("projectId", RemovedField::ProjectQualifier),
    ("project", RemovedField::ProjectQualifier),
    ("actingFor", RemovedField::ActingFor),
];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadCreateArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub area_id: AreaId,
    pub title: ResourceName,
    /// The thread's first post.
    pub body: PostText,
    /// Who the first post is addressed to; none by default.
    #[serde(default)]
    pub addressees: Vec<Addressee>,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for ThreadCreateArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = THREAD_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadJoinArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub thread_id: ThreadId,
    /// An observer reads until it posts, which makes it a participant. A participant by default.
    #[serde(default = "participant")]
    pub role: MemberRole,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

const fn participant() -> MemberRole {
    MemberRole::Participant
}

impl LinkToolArguments for ThreadJoinArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = THREAD_WRITE_REMOVED_INPUTS;
}

impl LinkToolArguments for ThreadPostArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = THREAD_WRITE_REMOVED_INPUTS;
}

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

pub const THREAD_REOPEN_DESCRIPTION: &str = "Reopen a resolved thread in Central by workspaceId and threadId. Pass your own requestId to resend safely. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadReopenArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub thread_id: ThreadId,
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for ThreadReopenArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = THREAD_WRITE_REMOVED_INPUTS;
}
