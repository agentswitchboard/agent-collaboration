//! The Central-backed tools of the collaboration client: each sends its arguments to the tool of
//! the same name and decodes the one typed output, whether the tool answered or refused.
use collaboration_protocol::McpEndpoint;
use serde::Serialize;
use switchboard_coordination_ports::notice_tools::NoticeCadenceSetArguments;
use switchboard_workspace_ports::backlog_write_tools::{
    BacklogAddArguments, BacklogCloseArguments, BacklogRemoveArguments, BacklogUpdateArguments,
};
use switchboard_workspace_ports::dependency_write_tools::{
    DependencyAddArguments, DependencyRemoveArguments,
};
use switchboard_workspace_ports::inbox_tools::{InboxAcknowledgeArguments, InboxFetchArguments};
use switchboard_workspace_ports::initiative_write_tools::{
    InitiativeCreateArguments, InitiativeSetProjectsArguments, InitiativeSetStatusArguments,
    InitiativeUpdateArguments,
};
use switchboard_workspace_ports::link_tool_result::LinkToolOutput;
use switchboard_workspace_ports::outgoing_write_tools::RequestStatusArguments;
use switchboard_workspace_ports::reference_write_tools::{
    ReferenceAddArguments, ReferenceLinkAddArguments, ReferenceLinkRemoveArguments,
    ReferenceRemoveArguments,
};
use switchboard_workspace_ports::role_write_tools::{
    RoleDeliverableGrantArguments, RoleDeliverableReleaseArguments, RoleProjectGrantArguments,
    RoleProjectReleaseArguments,
};
use switchboard_workspace_ports::thread_write_tools::{
    ThreadCreateArguments, ThreadJoinArguments, ThreadLeaveArguments, ThreadPostArguments,
    ThreadReopenArguments, ThreadResolveArguments,
};
use switchboard_workspace_ports::work_item_write_tools::{
    DeliverableCreateArguments, DeliverableSetStatusArguments, DeliverableUpdateArguments,
    IssueCreateArguments, IssueSetStatusArguments, IssueUpdateArguments,
};
use switchboard_workspace_ports::work_trail_write_tools::{
    ProposeOwnerDecisionArguments, WorkTrailAddArguments,
};
use switchboard_workspace_ports::workspace_list_tools::{
    AreaListArguments, BacklogListArguments, BoardSearchArguments, DeliverableListArguments,
    InitiativeListArguments, InitiativeShowArguments, IssueListArguments, PostListArguments,
    PostSearchArguments, ProjectListArguments, ReferenceListArguments, RoleListArguments,
    ThreadListArguments, ThreadMembersListArguments, WorkTrailShowArguments,
    WorkspaceListArguments,
};
use switchboard_workspace_ports::workspace_tools::{
    PostShowArguments, ProjectShowArguments, ThreadShowArguments,
};
use switchboard_workspace_ports::workspace_write_tools::{
    AreaArchiveArguments, AreaCreateArguments, AreaUpdateArguments, ProjectCreateArguments,
    ProjectSetStatusArguments, ProjectUpdateArguments,
};

use super::{ClientError, CollaborationClient};
use crate::api_connection::{DEFAULT_CALL_TIMEOUT, ToolAnswer, rejection_from_tool_failure};

impl CollaborationClient {
    pub async fn project_list(
        &self,
        arguments: ProjectListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("project_list", &arguments).await
    }

    pub async fn deliverable_list(
        &self,
        arguments: DeliverableListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("deliverable_list", &arguments).await
    }

    pub async fn issue_list(
        &self,
        arguments: IssueListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("issue_list", &arguments).await
    }

    pub async fn role_list(
        &self,
        arguments: RoleListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("role_list", &arguments).await
    }

    pub async fn backlog_list(
        &self,
        arguments: BacklogListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("backlog_list", &arguments).await
    }

    pub async fn thread_members_list(
        &self,
        arguments: ThreadMembersListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_members_list", &arguments).await
    }

    pub async fn reference_list(
        &self,
        arguments: ReferenceListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("reference_list", &arguments).await
    }

    pub async fn board_search(
        &self,
        arguments: BoardSearchArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("board_search", &arguments).await
    }

    pub async fn initiative_list(
        &self,
        arguments: InitiativeListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("initiative_list", &arguments).await
    }

    pub async fn initiative_show(
        &self,
        arguments: InitiativeShowArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("initiative_show", &arguments).await
    }

    pub async fn deliverable_update(
        &self,
        arguments: DeliverableUpdateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("deliverable_update", &arguments).await
    }

    pub async fn deliverable_set_status(
        &self,
        arguments: DeliverableSetStatusArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("deliverable_set_status", &arguments).await
    }

    pub async fn thread_reopen(
        &self,
        arguments: ThreadReopenArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_reopen", &arguments).await
    }

    pub async fn initiative_create(
        &self,
        arguments: InitiativeCreateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("initiative_create", &arguments).await
    }

    pub async fn initiative_update(
        &self,
        arguments: InitiativeUpdateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("initiative_update", &arguments).await
    }

    pub async fn initiative_set_status(
        &self,
        arguments: InitiativeSetStatusArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("initiative_set_status", &arguments).await
    }

    pub async fn initiative_set_projects(
        &self,
        arguments: InitiativeSetProjectsArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("initiative_set_projects", &arguments).await
    }

    /// Reads one thread from Central; a refusal arrives as the same typed output.
    pub async fn thread_show(
        &self,
        arguments: ThreadShowArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_show", &arguments).await
    }

    /// Reads one project from Central; a refusal arrives as the same typed output.
    pub async fn project_show(
        &self,
        arguments: ProjectShowArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("project_show", &arguments).await
    }

    /// Reads one post from Central; a refusal arrives as the same typed output.
    pub async fn post_show(
        &self,
        arguments: PostShowArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("post_show", &arguments).await
    }

    /// Lists one page of threads from Central; a refusal arrives as the same typed output.
    pub async fn thread_list(
        &self,
        arguments: ThreadListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_list", &arguments).await
    }

    /// Lists one page of posts from Central; a refusal arrives as the same typed output.
    pub async fn post_list(
        &self,
        arguments: PostListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("post_list", &arguments).await
    }

    /// Searches one page of posts in Central; a refusal arrives as the same typed output.
    pub async fn post_search(
        &self,
        arguments: PostSearchArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("post_search", &arguments).await
    }

    /// Reads one page of a project's work log from Central; a refusal arrives as the same
    /// typed output.
    pub async fn work_trail_show(
        &self,
        arguments: WorkTrailShowArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("work_trail_show", &arguments).await
    }

    /// Resolves one thread in Central; a refusal arrives as the same typed output.
    pub async fn thread_resolve(
        &self,
        arguments: ThreadResolveArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_resolve", &arguments).await
    }

    /// Leaves one thread in Central; a refusal arrives as the same typed output.
    pub async fn thread_leave(
        &self,
        arguments: ThreadLeaveArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_leave", &arguments).await
    }

    /// Posts to one thread through this Mac's outbox; a refusal arrives as the same typed
    /// output.
    pub async fn thread_post(
        &self,
        arguments: ThreadPostArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_post", &arguments).await
    }

    /// Creates one thread in Central at once; a refusal arrives as the same typed output.
    pub async fn thread_create(
        &self,
        arguments: ThreadCreateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_create", &arguments).await
    }

    /// Joins one thread in Central at once; a refusal arrives as the same typed output.
    pub async fn thread_join(
        &self,
        arguments: ThreadJoinArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_join", &arguments).await
    }

    /// Adds one entry to a project's work log at once; a refusal arrives as the same typed
    /// output.
    pub async fn work_trail_add(
        &self,
        arguments: WorkTrailAddArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("work_trail_add", &arguments).await
    }

    pub async fn work_trail_propose_owner_decision(
        &self,
        arguments: ProposeOwnerDecisionArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("work_trail_propose_owner_decision", &arguments)
            .await
    }

    /// Reads one page of the caller's unread board changes; a refusal arrives as the same
    /// typed output.
    pub async fn inbox_fetch(
        &self,
        arguments: InboxFetchArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("inbox_fetch", &arguments).await
    }

    /// Marks board changes read through a position; a refusal arrives as the same typed
    /// output.
    pub async fn inbox_acknowledge(
        &self,
        arguments: InboxAcknowledgeArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("inbox_acknowledge", &arguments).await
    }

    /// Lists one page of a workspace's areas; a refusal arrives as the same typed output.
    pub async fn area_list(
        &self,
        arguments: AreaListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("area_list", &arguments).await
    }

    /// Creates one area in Central at once; a refusal arrives as the same typed output.
    pub async fn area_create(
        &self,
        arguments: AreaCreateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("area_create", &arguments).await
    }

    /// Creates one project in Central at once; a refusal arrives as the same typed output.
    pub async fn project_create(
        &self,
        arguments: ProjectCreateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("project_create", &arguments).await
    }

    /// Renames one area, and replaces its description when one is given, in Central at once; a
    /// refusal arrives as the same typed output.
    pub async fn area_update(
        &self,
        arguments: AreaUpdateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("area_update", &arguments).await
    }

    /// Archives one area in Central at once; a refusal arrives as the same typed output.
    pub async fn area_archive(
        &self,
        arguments: AreaArchiveArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("area_archive", &arguments).await
    }

    /// Retitles one project, and replaces its description when one is given, in Central at
    /// once; a refusal arrives as the same typed output.
    pub async fn project_update(
        &self,
        arguments: ProjectUpdateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("project_update", &arguments).await
    }

    /// Sets one project's status in Central at once; a refusal arrives as the same typed
    /// output.
    pub async fn project_set_status(
        &self,
        arguments: ProjectSetStatusArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("project_set_status", &arguments).await
    }

    /// Creates one deliverable in a project in Central at once; a refusal arrives as the same
    /// typed output.
    pub async fn deliverable_create(
        &self,
        arguments: DeliverableCreateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("deliverable_create", &arguments).await
    }

    /// Creates one issue in a deliverable in Central at once; a refusal arrives as the same
    /// typed output.
    pub async fn issue_create(
        &self,
        arguments: IssueCreateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("issue_create", &arguments).await
    }

    /// Retitles one issue in Central at once; a refusal arrives as the same typed output.
    pub async fn issue_update(
        &self,
        arguments: IssueUpdateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("issue_update", &arguments).await
    }

    /// Sets one issue's status in Central at once; a refusal arrives as the same typed output.
    pub async fn issue_set_status(
        &self,
        arguments: IssueSetStatusArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("issue_set_status", &arguments).await
    }

    /// Grants a project role in Central at once; a refusal arrives as the same typed output.
    pub async fn role_project_grant(
        &self,
        arguments: RoleProjectGrantArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("role_project_grant", &arguments).await
    }

    /// Releases a project role in Central at once; a refusal arrives as the same typed output.
    pub async fn role_project_release(
        &self,
        arguments: RoleProjectReleaseArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("role_project_release", &arguments).await
    }

    /// Grants a deliverable role in Central at once; a refusal arrives as the same typed output.
    pub async fn role_deliverable_grant(
        &self,
        arguments: RoleDeliverableGrantArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("role_deliverable_grant", &arguments).await
    }

    /// Releases a deliverable role in Central at once; a refusal arrives as the same typed output.
    pub async fn role_deliverable_release(
        &self,
        arguments: RoleDeliverableReleaseArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("role_deliverable_release", &arguments).await
    }

    /// Adds a deliverable dependency in Central at once; a refusal arrives as the same typed
    /// output.
    pub async fn dependency_add(
        &self,
        arguments: DependencyAddArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("dependency_add", &arguments).await
    }

    /// Removes a deliverable dependency in Central at once; a refusal arrives as the same typed
    /// output.
    pub async fn dependency_remove(
        &self,
        arguments: DependencyRemoveArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("dependency_remove", &arguments).await
    }

    /// Adds an open backlog item in Central at once; a refusal arrives as the same typed output.
    pub async fn backlog_add(
        &self,
        arguments: BacklogAddArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("backlog_add", &arguments).await
    }

    /// Updates an open backlog item in Central at once; a refusal arrives as the same typed
    /// output.
    pub async fn backlog_update(
        &self,
        arguments: BacklogUpdateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("backlog_update", &arguments).await
    }

    /// Removes a backlog item in Central at once; a refusal arrives as the same typed output.
    pub async fn backlog_remove(
        &self,
        arguments: BacklogRemoveArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("backlog_remove", &arguments).await
    }

    /// Closes an open backlog item in Central at once; a refusal arrives as the same typed output.
    pub async fn backlog_close(
        &self,
        arguments: BacklogCloseArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("backlog_close", &arguments).await
    }

    /// Adds a typed item reference in Central at once; a refusal arrives as the same typed output.
    pub async fn reference_add(
        &self,
        arguments: ReferenceAddArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("reference_add", &arguments).await
    }

    /// Removes an item reference in Central at once; a refusal arrives as the same typed output.
    pub async fn reference_remove(
        &self,
        arguments: ReferenceRemoveArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("reference_remove", &arguments).await
    }

    /// Adds an external URL link in Central at once; a refusal arrives as the same typed output.
    pub async fn reference_link_add(
        &self,
        arguments: ReferenceLinkAddArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("reference_link_add", &arguments).await
    }

    /// Removes an external URL link in Central at once; a refusal arrives as the same typed
    /// output.
    pub async fn reference_link_remove(
        &self,
        arguments: ReferenceLinkRemoveArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("reference_link_remove", &arguments).await
    }

    /// Reads what became of one of the caller's own writes; a refusal arrives as the same
    /// typed output.
    pub async fn request_status(
        &self,
        arguments: RequestStatusArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("request_status", &arguments).await
    }

    /// Lists one page of the workspaces this Mac may serve; a refusal arrives as the same typed
    /// output.
    pub async fn workspace_list(
        &self,
        arguments: WorkspaceListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("workspace_list", &arguments).await
    }

    /// Sets how often Central writes board notices into the calling session, at once, on the
    /// coordination endpoint; a refusal arrives as the same typed output.
    pub async fn notice_cadence_set(
        &self,
        arguments: NoticeCadenceSetArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call_on(McpEndpoint::Coordination, "notice_cadence_set", &arguments)
            .await
    }

    /// Calls one Central-backed tool on the workspace endpoint.
    async fn link_call<Args: Serialize>(
        &self,
        tool: &str,
        arguments: &Args,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call_on(McpEndpoint::Workspace, tool, arguments)
            .await
    }

    /// Calls one Central-backed tool on the endpoint that serves it. Its tool errors carry the
    /// same typed output, so both a success and a refusal decode into it.
    async fn link_call_on<Args: Serialize>(
        &self,
        endpoint: McpEndpoint,
        tool: &str,
        arguments: &Args,
    ) -> Result<LinkToolOutput, ClientError> {
        let arguments = serde_json::to_value(arguments)
            .map_err(|_| ClientError::InvalidRequest("invalid Central tool arguments"))?;
        match self
            .connection
            .answer_with_timeout(endpoint, tool, arguments, DEFAULT_CALL_TIMEOUT)
            .await?
        {
            ToolAnswer::Success(value) => serde_json::from_value(value)
                .map_err(|_| ClientError::Protocol("invalid Central tool result")),
            ToolAnswer::Failure(value) => {
                <LinkToolOutput as serde::Deserialize>::deserialize(&value)
                    .map_err(|_| rejection_from_tool_failure(value))
            }
        }
    }
}
