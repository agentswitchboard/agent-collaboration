//! Arguments of the Central-backed tools that read one page of a list.
//!
//! Each list pages with Central's list cursor (the end to start from and an optional position)
//! and a page limit, both passed to Central unchanged.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use workspace_model::{
    AreaId, ChangePosition, DeliverableId, InitiativeId, ItemRef, ListCursor, ListOrder, PageLimit,
    PostScope, ProjectId, SearchQuery, SearchableKind, ThreadId, TrailTag,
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

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkItemScope {
    Project { project_id: ProjectId },
    Deliverable { deliverable_id: DeliverableId },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReferenceDirection {
    To,
    From,
    Links,
}

pub const PROJECT_LIST_DESCRIPTION: &str = "List projects in an area by areaId. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start and the next cursor to continue. Report your current callerSessionId.";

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

pub const DELIVERABLE_LIST_DESCRIPTION: &str = "List deliverables in a project by projectId. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start and the next cursor to continue. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeliverableListArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for DeliverableListArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}

pub const ISSUE_LIST_DESCRIPTION: &str = "List issues in a project or one deliverable. Set scope to a project with projectId or a deliverable with deliverableId. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start and the next cursor to continue. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueListArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub scope: WorkItemScope,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for IssueListArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}

pub const ROLE_LIST_DESCRIPTION: &str = "List project or deliverable role holders. Set scope to a project with projectId or a deliverable with deliverableId. includeEnded adds former holders. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start and the next cursor to continue. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoleListArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub scope: WorkItemScope,
    #[serde(default)]
    pub include_ended: bool,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for RoleListArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}

pub const BACKLOG_LIST_DESCRIPTION: &str = "List backlog items in an area by areaId. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start and the next cursor to continue. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BacklogListArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub area_id: AreaId,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for BacklogListArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}

pub const THREAD_MEMBERS_LIST_DESCRIPTION: &str = "List thread members by threadId. includeLeft adds former members. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start and the next cursor to continue. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadMembersListArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub thread_id: ThreadId,
    #[serde(default)]
    pub include_left: bool,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for ThreadMembersListArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}

pub const REFERENCE_LIST_DESCRIPTION: &str = "List references to or from an item, or its external links. Use direction \"to\", \"from\" or \"links\". Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start and the next cursor to continue. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReferenceListArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub item: ItemRef,
    pub direction: ReferenceDirection,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for ReferenceListArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}

pub const BOARD_SEARCH_DESCRIPTION: &str = "Search areas, initiatives and projects by text. Choose itemKind all, area, initiative or project. includeArchived adds archived areas. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start and the next cursor to continue. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardSearchArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub text: SearchQuery,
    pub item_kind: SearchableKind,
    #[serde(default)]
    pub include_archived: bool,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for BoardSearchArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}

pub const INITIATIVE_LIST_DESCRIPTION: &str = "List initiatives in this workspace. Pass cursor {\"order\":\"newestFirst\"} or {\"order\":\"oldestFirst\"} to start and the next cursor to continue. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InitiativeListArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub cursor: ListCursor,
    pub limit: PageLimit,
}

impl LinkToolArguments for InitiativeListArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = LIST_REMOVED_INPUTS;
}

pub const INITIATIVE_SHOW_DESCRIPTION: &str = "Read one initiative and its projects in their assigned order by initiativeId. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InitiativeShowArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub initiative_id: InitiativeId,
}

impl LinkToolArguments for InitiativeShowArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] =
        &[("protocolVersion", RemovedField::ProtocolVersion)];
}
