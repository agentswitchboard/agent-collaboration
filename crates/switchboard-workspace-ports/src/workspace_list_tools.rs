//! Arguments of the Central-backed tools that read one page of a list.
//!
//! Each list pages with Central's list cursor (the end to start from and an optional position)
//! and a page limit, both passed to Central unchanged.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use workspace_model::{
    AreaId, ChangePosition, ListCursor, ListOrder, PageLimit, PostScope, ProjectId, SearchQuery,
    TrailTag,
};

use crate::link_tool_result::{LinkToolArguments, removed_input_by_name};
use crate::workspace_tools::{SessionId, WorkspaceId};
use central_tool_port::RemovedField;

pub const THREAD_LIST_DESCRIPTION: &str = "List one page of threads from Central: in one area by areaId, or in the whole workspace without it. followedOnly keeps the threads you are a member of. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start, and the answer's next cursor to continue. Report your current callerSessionId.";
pub const POST_LIST_DESCRIPTION: &str = "List one page of posts from Central in a scope: {\"kind\":\"workspace\"}, {\"kind\":\"area\",\"areaId\":...} or {\"kind\":\"thread\",\"threadId\":...}. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start, and the answer's next cursor to continue. Report your current callerSessionId.";
pub const POST_SEARCH_DESCRIPTION: &str = "Search one page of posts in Central for text, in a scope: {\"kind\":\"workspace\"}, {\"kind\":\"area\",\"areaId\":...} or {\"kind\":\"thread\",\"threadId\":...}. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start, and the answer's next cursor to continue. Report your current callerSessionId.";

/// The removed inputs every list shares: the link versions itself, and reads no longer freeze
/// a top-of-range bound.
const LIST_REMOVED_INPUTS: &[(&str, RemovedField)] = &[
    ("protocolVersion", RemovedField::ProtocolVersion),
    ("rangeTop", RemovedField::RangeTop),
];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadListArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    /// The area to list; without it, the whole workspace.
    #[serde(default)]
    pub area_id: Option<AreaId>,
    /// Only the threads the caller is a current member of.
    #[serde(default)]
    pub followed_only: bool,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for ThreadListArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PostListArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub scope: PostScope,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for PostListArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;

    fn removed_input(value: &Value) -> Option<RemovedField> {
        project_post_scope(value).or_else(|| removed_input_by_name(Self::REMOVED_INPUTS, value))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PostSearchArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub scope: PostScope,
    pub text: SearchQuery,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for PostSearchArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;

    fn removed_input(value: &Value) -> Option<RemovedField> {
        project_post_scope(value).or_else(|| removed_input_by_name(Self::REMOVED_INPUTS, value))
    }
}

/// A post scope of kind `project`: threads belong to areas, so a project's posts are not one
/// query any more (A23).
fn project_post_scope(value: &Value) -> Option<RemovedField> {
    (value
        .get("scope")
        .and_then(|scope| scope.get("kind"))
        .and_then(Value::as_str)
        == Some("project"))
    .then_some(RemovedField::ProjectPostScope)
}

pub const WORK_TRAIL_SHOW_DESCRIPTION: &str = "Read one page of a project's work log from Central by workspaceId and projectId. With tags, only entries that carry every listed tag (tags [\"decision\"] is the decision view); without, every entry. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start, and the answer's next cursor to continue. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkTrailShowArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    /// Only entries that carry every listed tag; none listed matches every entry.
    #[serde(default)]
    pub tags: Vec<TrailTag>,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for WorkTrailShowArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}

pub const WORKSPACE_LIST_DESCRIPTION: &str = "List one page of the workspaces Central allows this Mac to serve. includeArchived adds archived ones. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start, and the answer's next cursor to continue. Report your current callerSessionId.";

pub const AREA_LIST_DESCRIPTION: &str = "List one page of a workspace's areas from Central by workspaceId; includeArchived also lists archived areas. A thread is created in an area, so this is where to find its areaId. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start, and the answer's next cursor to continue. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AreaListArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    /// Also list archived areas.
    #[serde(default)]
    pub include_archived: bool,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for AreaListArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}

pub const PROJECT_LIST_DESCRIPTION: &str = "List one page of an area's projects from Central by workspaceId and areaId. Find the areaId with area_list. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start, and the answer's next cursor to continue. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectListArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub area_id: AreaId,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for ProjectListArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}

/// The directory read names no workspace: it lists the ones this Mac may serve.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceListArguments {
    pub caller_session_id: SessionId,
    /// Also list archived workspaces.
    #[serde(default)]
    pub include_archived: bool,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for WorkspaceListArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}
