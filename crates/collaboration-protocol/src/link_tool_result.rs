//! The one result every Central-backed tool returns, shared by the MCP server and the CLI.
//!
//! `result` is the closed discriminant an agent branches on; `text` is the wording the
//! collaboration application writes for it. Central's own reply is carried unchanged.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::central_tool_port::{
    CentralMailResult, ReplyPayload, RequestId, Timestamp, WorkspaceReply, WorkspaceResult,
};
pub use crate::message_tools::{MessageCallerRefusal, MessageFrontRefusal};
use crate::outgoing_write_status::{PendingThreadPost, RequestStatus};

/// The wire shape of a Central-backed tool's answer.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LinkToolOutput {
    pub result: LinkToolResult,
    /// The caller's own posts still on their way, on the thread reads that list them
    /// (`thread_show` and `post_list`) once the caller is admitted; absent on every other tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_pending_posts: Option<OwnPendingPosts>,
    pub text: String,
}

/// What happened to the tool's one request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LinkToolResult {
    /// Central's own answer, including its domain refusals, unchanged.
    Answered { reply: ReplyPayload },
    /// The write is kept in this Mac's outbox and leaves at `flush_at`.
    InOutbox {
        request_id: RequestId,
        flush_at: Timestamp,
    },
    /// An immediate write left this Mac and its answer was lost; it may have applied.
    Uncertain { request_id: RequestId },
    /// A read left this Mac and its answer was lost; reading again is safe.
    ReadAnswerLost,
    /// Nothing reached Central, or the link refused the request before it was sent.
    Refused { code: LinkRefusal },
    /// What became of one of the caller's own writes (`request_status`).
    Status {
        request_id: RequestId,
        status: RequestStatus,
    },
}

impl LinkToolResult {
    /// Only Central's done answer, an outbox receipt and a status that was read are successes;
    /// every other answer is a tool error that still carries this typed result.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        match self {
            Self::Answered { reply } => match reply {
                ReplyPayload::Workspace(WorkspaceReply { result, .. }) => match result {
                    WorkspaceResult::Done(_) => true,
                    WorkspaceResult::Refused(_)
                    | WorkspaceResult::NotFound { .. }
                    | WorkspaceResult::Conflict
                    | WorkspaceResult::OutcomeUnknown
                    | WorkspaceResult::CentralUnavailable => false,
                },
                ReplyPayload::Mail(result) => match result {
                    CentralMailResult::Done(_) => true,
                    CentralMailResult::Refused(_)
                    | CentralMailResult::Conflict
                    | CentralMailResult::OutcomeUnknown
                    | CentralMailResult::CentralUnavailable => false,
                },
            },
            Self::InOutbox { .. } => true,
            Self::Status { status, .. } => status.was_read(),
            Self::Uncertain { .. } | Self::ReadAnswerLost | Self::Refused { .. } => false,
        }
    }
}

/// Why the Router refused before Central decided anything.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LinkRefusal {
    /// Central could not be reached and nothing was sent.
    CentralUnavailable,
    /// The outbox could not store the write, so nothing was kept.
    OutboxUnavailable,
    /// The request ID names a different stored write.
    RequestIdConflict,
    /// The link would not frame the request.
    InvalidRequest { reason: InvalidRequestReason },
    /// The input names a field this tool no longer accepts.
    RemovedInput { field: RemovedField },
    /// The input does not match the tool's schema.
    InvalidArguments,
    /// The calling session could not be admitted on this Mac.
    Caller { reason: MessageCallerRefusal },
    /// The Router's link to Central is not running for this call.
    RouterNotReady { state: MessageFrontRefusal },
    /// The Router's clock could not stamp a fresh write ID, so nothing was sent.
    RequestIdUnavailable,
}

/// The link's reason for not framing a request, as a closed public code.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum InvalidRequestReason {
    MalformedFrame,
    RequestIdPolicy { field: String },
    InvalidBatch,
    InvalidReceiptBatch,
    InvalidOffer,
    WrongDirection,
    TooLargeToSend,
    UnknownTypedCall,
    UnmeasurableWrite,
    UnstampedMessageRequired,
    InvalidSendTime,
}

/// Every input a Central-backed tool used to accept and now refuses by name.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RemovedField {
    /// `includeRedacted`: redaction deletes the text, so there is nothing to include.
    IncludeRedacted,
    /// `projectId` or `project` on a thread: a thread ID alone names the thread.
    ProjectQualifier,
    /// `protocolVersion`: the link versions itself.
    ProtocolVersion,
    /// A post scope of kind `project`: threads belong to areas, so a project's posts are not
    /// one query.
    ProjectPostScope,
    /// `rangeTop`: the old top-of-range bound froze a register for read marks, and reads no
    /// longer move them.
    RangeTop,
    /// `actingFor`: the caller is the attribution until sign-in gives a person one.
    ActingFor,
    /// `afterLeave`, `to` or `resolve` on leave: leaving neither resolves nor hands over the
    /// thread.
    AfterLeave,
    /// `areaId` or `projectId` on the inbox: the inbox is a workspace's, or one thread's.
    InboxScope,
}

impl RemovedField {
    /// The refusal's state and its next step. The MCP server and the command line both
    /// word a removed input from here, so the two say the same thing.
    #[must_use]
    pub const fn refusal_wording(self) -> (&'static str, &'static str) {
        match self {
            Self::IncludeRedacted => (
                "includeRedacted is no longer accepted: redaction deletes the text, so there is nothing to include",
                "Omit includeRedacted and call again.",
            ),
            Self::ProjectQualifier => (
                "The project qualifier (projectId or project) is no longer accepted: a thread ID alone names the thread",
                "Omit it and identify the thread with workspaceId and threadId.",
            ),
            Self::ProtocolVersion => (
                "protocolVersion is no longer accepted: the link versions itself",
                "Omit protocolVersion and call again.",
            ),
            Self::ProjectPostScope => (
                "A project scope is no longer accepted for posts: threads belong to areas, so a project's posts are not one query",
                "List the threads that reference the project's deliverables, then list each thread's posts with a thread scope.",
            ),
            Self::RangeTop => (
                "rangeTop is no longer accepted: reads no longer freeze a top-of-range bound",
                "Omit rangeTop and page with the list cursor.",
            ),
            Self::ActingFor => (
                "actingFor is no longer accepted: the calling session is the attribution",
                "Omit actingFor and call again.",
            ),
            Self::InboxScope => (
                "areaId and projectId are no longer accepted on the inbox: the inbox is the workspace's, across the threads you follow",
                "Omit them; acknowledge one thread with scope {\"kind\":\"thread\",\"thread_id\":...}.",
            ),
            Self::AfterLeave => (
                "afterLeave, to and resolve are no longer accepted: leaving neither resolves nor hands over the thread",
                "To resolve it, call thread_resolve first, then leave with only the thread.",
            ),
        }
    }
}

impl LinkToolOutput {
    /// The refusal of a removed input, before anything is sent: the result and text the MCP
    /// server returns for it.
    #[must_use]
    pub fn removed_input(field: RemovedField) -> Self {
        let (state, next_step) = field.refusal_wording();
        Self {
            result: LinkToolResult::Refused {
                code: LinkRefusal::RemovedInput { field },
            },
            own_pending_posts: None,
            text: format!("{state}. {next_step}"),
        }
    }
}

/// A tool's arguments, with the old inputs it refuses as removed rather than unknown.
pub trait LinkToolArguments: DeserializeOwned + JsonSchema {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)];

    /// The removed input `value` carries, when it does not decode; by default, the first
    /// removed name it holds.
    fn removed_input(value: &Value) -> Option<RemovedField> {
        removed_input_by_name(Self::REMOVED_INPUTS, value)
    }
}

/// The first of `removed` that `value` names.
#[must_use]
pub fn removed_input_by_name(
    removed: &[(&str, RemovedField)],
    value: &Value,
) -> Option<RemovedField> {
    removed
        .iter()
        .find_map(|(name, field)| value.get(name).map(|_| *field))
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
