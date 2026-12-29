//! Arguments of the workspace tools that read from or write to Central.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_ids::SessionId;
pub use workspace_model::{PostId, ProjectId, ThreadId, WorkspaceId};

use crate::link_tool_result::LinkToolArguments;
use central_tool_port::RemovedField;

pub const THREAD_SHOW_DESCRIPTION: &str = "Read one thread from Central by workspaceId and threadId. Report your current callerSessionId. This reads the thread itself, not its posts.";
pub const PROJECT_SHOW_DESCRIPTION: &str = "Read one project from Central by workspaceId and projectId. Report your current callerSessionId.";
pub const POST_SHOW_DESCRIPTION: &str =
    "Read one post from Central by workspaceId and postId. Report your current callerSessionId.";

/// The command-line forms of the Central-backed tools, one line each.
pub const WORKSPACE_CLI_HELP: &str = concat!(
    "  thread show --workspace-id UUID THREAD_ID [--json]\n",
    "  initiative show --workspace-id UUID INITIATIVE_ID [--json]\n",
    "  project list --workspace-id UUID --area-id UUID [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  deliverable list --workspace-id UUID --project-id UUID [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  issue list --workspace-id UUID (--project-id UUID|--deliverable-id UUID) [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  role list --workspace-id UUID (--project-id UUID|--deliverable-id UUID) [--include-ended] [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  backlog list --workspace-id UUID --area-id UUID [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  thread members-list --workspace-id UUID --thread-id UUID [--include-left] [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  reference list --workspace-id UUID --item JSON --direction to|from|links [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  board search --workspace-id UUID --text TEXT [--item-kind all|area|project|initiative] [--include-archived] [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  initiative list --workspace-id UUID [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  project show --workspace-id UUID PROJECT_ID [--json]\n",
    "  project create --workspace-id UUID --area-id UUID --title TEXT --description TEXT [--lead JSON] [--request-id UUID] [--json]\n",
    "  project update --workspace-id UUID PROJECT_ID --title TEXT [--description TEXT] [--request-id UUID] [--json]\n",
    "  project set-status --workspace-id UUID PROJECT_ID --status backlog|open|on-hold|closed [--request-id UUID] [--json]\n",
    "  initiative create --workspace-id UUID --name TEXT --description TEXT [--request-id UUID] [--json]\n",
    "  initiative update --workspace-id UUID INITIATIVE_ID --name TEXT --description TEXT [--request-id UUID] [--json]\n",
    "  initiative set-status --workspace-id UUID INITIATIVE_ID --status backlog|open|on-hold|closed [--request-id UUID] [--json]\n",
    "  initiative set-projects --workspace-id UUID INITIATIVE_ID --project-ids JSON_ARRAY [--request-id UUID] [--json]\n",
    "  deliverable update --workspace-id UUID DELIVERABLE_ID --title TEXT [--request-id UUID] [--json]\n",
    "  deliverable set-status --workspace-id UUID DELIVERABLE_ID --status backlog|open|on-hold|closed [--request-id UUID] [--json]\n",
    "  thread reopen --workspace-id UUID THREAD_ID [--request-id UUID] [--json]\n",
    "  deliverable create --workspace-id UUID --project-id UUID --title TEXT [--request-id UUID] [--json]\n",
    "  issue create --workspace-id UUID --deliverable-id UUID --title TEXT [--request-id UUID] [--json]\n",
    "  issue update --workspace-id UUID ISSUE_ID --title TEXT [--request-id UUID] [--json]\n",
    "  issue set-status --workspace-id UUID ISSUE_ID --status backlog|open|on-hold|closed [--request-id UUID] [--json]\n",
    "  post show --workspace-id UUID POST_ID [--json]\n",
    "  thread list --workspace-id UUID [--area-id UUID] [--followed-only] [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  post list --workspace-id UUID [--area-id UUID|--thread-id UUID] [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  post search --workspace-id UUID [--area-id UUID|--thread-id UUID] --text TEXT [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  work-trail show --workspace-id UUID PROJECT_ID [--tag TAG]... [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  work-trail add --workspace-id UUID PROJECT_ID --category decision-agent|decision-owner|log --body TEXT [--tag TAG]... [--supersedes ENTRY_ID] [--deliverable-id UUID] [--request-id UUID] [--json]\n",
    "  thread resolve --workspace-id UUID THREAD_ID --reason TEXT [--request-id UUID] [--json]\n",
    "  thread leave --workspace-id UUID THREAD_ID [--request-id UUID] [--json]\n",
    "  thread post --workspace-id UUID THREAD_ID --body TEXT [--addressee JSON]... [--request-id UUID] [--json]\n",
    "  thread create --workspace-id UUID --area-id UUID --title TEXT --body TEXT [--addressee JSON]... [--request-id UUID] [--json]\n",
    "  thread join --workspace-id UUID THREAD_ID [--role participant|observer] [--request-id UUID] [--json]\n",
    "  area list --workspace-id UUID [--include-archived] [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  area create --workspace-id UUID --name TEXT --description TEXT [--request-id UUID] [--json]\n",
    "  area update --workspace-id UUID AREA_ID --name TEXT [--description TEXT] [--request-id UUID] [--json]\n",
    "  area archive --workspace-id UUID AREA_ID [--request-id UUID] [--json]\n",
    "  request status REQUEST_ID --workspace-id UUID [--json]\n",
    "  inbox fetch --workspace-id UUID [--thread-id UUID] [--after N] --limit N [--json]\n",
    "  inbox acknowledge --workspace-id UUID [--thread-id UUID] --through N [--request-id UUID] [--json]\n",
    "  workspace list [--include-archived] [--order newest-first|oldest-first] [--position N] --limit N [--json]\n",
    "  role project-grant --workspace-id UUID --project-id UUID --role lead|advisor --holder JSON [--request-id UUID] [--json]\n",
    "  role project-release --workspace-id UUID --project-id UUID --role lead|advisor [--request-id UUID] [--json]\n",
    "  role deliverable-grant --workspace-id UUID --deliverable-id UUID --role implementer|verifier|reviewer --holder JSON [--request-id UUID] [--json]\n",
    "  role deliverable-release --workspace-id UUID --deliverable-id UUID --role implementer|verifier|reviewer [--request-id UUID] [--json]\n",
    "  dependency add --workspace-id UUID --blocking UUID --blocked UUID [--request-id UUID] [--json]\n",
    "  dependency remove --workspace-id UUID DEPENDENCY_ID [--request-id UUID] [--json]\n",
    "  backlog add --workspace-id UUID --area-id UUID --title TEXT --description TEXT [--request-id UUID] [--json]\n",
    "  backlog update --workspace-id UUID ITEM_ID --title TEXT --description TEXT [--request-id UUID] [--json]\n",
    "  backlog remove --workspace-id UUID ITEM_ID [--request-id UUID] [--json]\n",
    "  backlog close --workspace-id UUID ITEM_ID --note TEXT [--link JSON] [--request-id UUID] [--json]\n",
    "  reference add --workspace-id UUID --source JSON --target JSON [--details JSON] [--request-id UUID] [--json]\n",
    "  reference remove --workspace-id UUID REFERENCE_ID [--request-id UUID] [--json]\n",
    "  reference link-add --workspace-id UUID --source JSON --url URL --title TEXT [--details JSON] [--request-id UUID] [--json]\n",
    "  reference link-remove --workspace-id UUID LINK_ID [--request-id UUID] [--json]\n",
);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadShowArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub thread_id: ThreadId,
}

impl LinkToolArguments for ThreadShowArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = &[
        ("includeRedacted", RemovedField::IncludeRedacted),
        ("protocolVersion", RemovedField::ProtocolVersion),
        ("projectId", RemovedField::ProjectQualifier),
        ("project", RemovedField::ProjectQualifier),
    ];
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectShowArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
}

impl LinkToolArguments for ProjectShowArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] =
        &[("protocolVersion", RemovedField::ProtocolVersion)];
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PostShowArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub post_id: PostId,
}

impl LinkToolArguments for PostShowArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] =
        &[("protocolVersion", RemovedField::ProtocolVersion)];
}
