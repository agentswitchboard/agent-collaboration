//! Arguments of the board inbox tools: a workspace's unread changes across the threads the
//! caller follows, and the read mark that acknowledges them, for the inbox or one thread.
//!
//! The inbox belongs to a workspace; an area or a project has none (owner, 28 Nov, option 2A).
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_model::{ChangePosition, PageLimit, ReadScope, RequestId};

use crate::link_tool_result::LinkToolArguments;
use crate::workspace_tools::{SessionId, ThreadId, WorkspaceId};
use central_tool_port::RemovedField;

pub const INBOX_FETCH_DESCRIPTION: &str = "Read one page of your unread board changes in a workspace from Central, across the threads you follow, or in one followed thread with threadId, oldest first. Pass the answer's nextAfter as after to continue, and acknowledge what you read with inbox_acknowledge. Report your current callerSessionId.";
pub const INBOX_ACKNOWLEDGE_DESCRIPTION: &str = "Mark your board changes read through a change position in Central, for the whole inbox ({\"kind\":\"inbox\"}) or one thread ({\"kind\":\"thread\",\"thread_id\":...}). Changes after that position stay unread. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";

/// The removed inputs both inbox tools share: the link versions itself, and the inbox is the
/// workspace's or one thread's, never an area's or a project's.
const INBOX_REMOVED_INPUTS: &[(&str, RemovedField)] = &[
    ("protocolVersion", RemovedField::ProtocolVersion),
    ("areaId", RemovedField::InboxScope),
    ("projectId", RemovedField::InboxScope),
    ("rangeTop", RemovedField::RangeTop),
];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxFetchArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    /// Continue after this change position; from your read mark without it.
    #[serde(default)]
    pub after: Option<ChangePosition>,
    pub limit: PageLimit,
    /// One followed thread's unread changes; every followed thread's without it.
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
}

impl LinkToolArguments for InboxFetchArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = INBOX_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxAcknowledgeArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    /// The whole inbox, or one thread.
    pub scope: ReadScope,
    /// Changes through this position read as read; later ones stay unread.
    pub through: ChangePosition,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for InboxAcknowledgeArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = INBOX_REMOVED_INPUTS;
}
