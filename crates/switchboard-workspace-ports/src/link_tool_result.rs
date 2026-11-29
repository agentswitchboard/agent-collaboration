//! The one result every Central-backed tool returns, shared by the MCP server and the CLI.
//!
//! `result` is the closed discriminant an agent branches on; `text` is the wording the
//! collaboration application writes for it. Central's own reply is carried unchanged.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use central_tool_port::{
    CentralMailResult, LinkRefusal, PendingThreadPost, RemovedField, ReplyPayload, RequestId,
    RequestStatus, Timestamp, WorkspaceReply, WorkspaceResult,
};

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
