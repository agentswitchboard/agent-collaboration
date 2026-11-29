//! The inputs Central-backed tools used to accept and now refuse by name, with the wording
//! both the MCP server and the command line give for each.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
