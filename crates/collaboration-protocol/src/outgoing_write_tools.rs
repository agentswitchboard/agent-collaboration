//! The caller's own outgoing writes: what became of one (`request_status`, #16), and the
//! posts still on their way that the caller's own thread reads list beside Central's answer.
//!
//! Only the session that made a write can see it here; another session asking about the same
//! request ID is told it is not found.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_model::{ChangePosition, PostId, PostText, RequestId, Timestamp};

use crate::link_tool_result::{LinkRefusal, LinkToolArguments, RemovedField};
pub use crate::message_tools::MessageWriteRefusal;
use crate::workspace_tools::{SessionId, ThreadId, WorkspaceId};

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

/// What became of one of the caller's own writes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RequestStatus {
    /// Kept in this Mac's outbox; it leaves at `flush_at`.
    InOutbox { flush_at: Timestamp },
    /// Left this Mac; Central's answer has not arrived yet.
    Sent,
    /// Central's retained answer, unchanged.
    Answered {
        reply: central_link_protocol::ReplyPayload,
    },
    /// The write was refused, by this Mac or by Central.
    Refused { reason: MessageWriteRefusal },
    /// The Router stopped trying after 15 minutes.
    Ended { reason: RequestEndReason },
    /// No write of this caller has this request ID in this scope.
    NotFound,
    /// The status could not be read now; this says nothing about whether the write exists.
    StatusUnavailable,
}

impl RequestStatus {
    /// A status read succeeds when it found out where the write stands, including that this
    /// caller has none by that ID; only an unreadable status is a failed read.
    #[must_use]
    pub const fn was_read(&self) -> bool {
        !matches!(self, Self::StatusUnavailable)
    }
}

/// Why the Router stopped trying to send a write.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RequestEndReason {
    /// It never left this Mac within 15 minutes.
    NotSentWithin15Minutes,
    /// It left, but Central's answer never arrived within 15 minutes.
    NotConfirmedWithin15Minutes,
}

/// One of the caller's own thread posts that this Mac's outbox still accounts for.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingThreadPost {
    pub request_id: RequestId,
    /// The workspace the post was written to; none only for a post written without one.
    pub workspace_id: Option<WorkspaceId>,
    pub thread_id: ThreadId,
    /// The minute mark the post left, or leaves, this Mac at.
    pub flush_at: Timestamp,
    pub state: PendingPostState,
}

/// Where one pending post stands. Only the states before Central's answer carry the text:
/// the Mac keeps it only until Central answers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PendingPostState {
    /// Still in this Mac's outbox.
    InOutbox { body: PostText },
    /// Sent, and Central's answer has not arrived; it may already be in Central.
    SentAwaitingConfirmation { body: PostText },
    /// Central committed it as this post.
    Confirmed {
        post_id: PostId,
        position: ChangePosition,
    },
    /// Refused, by this Mac or by Central; it was not posted.
    Refused { reason: MessageWriteRefusal },
    /// The Router stopped trying after 15 minutes; its text is gone.
    Ended { reason: RequestEndReason },
}

/// The caller's own posts on their way to the thread or workspace a read shows, listed beside
/// Central's answer and never mixed into it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum OwnPendingPosts {
    /// Every matching post this Mac still accounts for that Central's answer does not show.
    Listed { posts: Vec<PendingThreadPost> },
    /// This Mac's outbox could not be read, so pending posts are unknown, not absent.
    Unavailable { code: LinkRefusal },
}
