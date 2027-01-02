//! Each Central-backed tool's inputs mapped to its one request: no lookups, no extra calls.
use central_tool_port::{ItemRef, ListQuery, RequestId, WorkspaceOperation, WorkspaceRequest};
use switchboard_workspace_ports::backlog_write_tools::{
    BacklogAddArguments, BacklogCloseArguments, BacklogRemoveArguments, BacklogUpdateArguments,
};
use switchboard_workspace_ports::dependency_write_tools::{
    DependencyAddArguments, DependencyRemoveArguments,
};
use switchboard_workspace_ports::inbox_tools::{InboxAcknowledgeArguments, InboxFetchArguments};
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
    ThreadResolveArguments,
};
use switchboard_workspace_ports::work_item_write_tools::{
    DeliverableCreateArguments, IssueCreateArguments, IssueSetStatusArguments, IssueUpdateArguments,
};
use switchboard_workspace_ports::work_trail_write_tools::WorkTrailAddArguments;
use switchboard_workspace_ports::workspace_list_tools::{
    AreaListArguments, PostListArguments, PostSearchArguments, ProjectListArguments,
    ThreadListArguments, WorkTrailShowArguments, WorkspaceListArguments,
};
use switchboard_workspace_ports::workspace_tools::{
    PostShowArguments, ProjectShowArguments, ThreadShowArguments, WorkspaceId,
};
use switchboard_workspace_ports::workspace_write_tools::{
    AreaArchiveArguments, AreaCreateArguments, AreaUpdateArguments, ProjectCreateArguments,
    ProjectSetStatusArguments, ProjectUpdateArguments,
};

/// A read names its workspace and carries no write ID.
fn workspace_read(workspace_id: WorkspaceId, operation: WorkspaceOperation) -> WorkspaceRequest {
    WorkspaceRequest {
        request_id: None,
        workspace_id: Some(workspace_id),
        operation,
    }
}

/// `thread_show`: the thread ID alone names the thread.
pub(super) fn thread_show_request(input: ThreadShowArguments) -> WorkspaceRequest {
    workspace_read(
        input.workspace_id,
        WorkspaceOperation::Show {
            item: ItemRef::Thread(input.thread_id),
        },
    )
}

/// `project_show`: one Show of the project.
pub(super) fn project_show_request(input: ProjectShowArguments) -> WorkspaceRequest {
    workspace_read(
        input.workspace_id,
        WorkspaceOperation::Show {
            item: ItemRef::Project(input.project_id),
        },
    )
}

/// `post_show`: one Show of the post.
pub(super) fn post_show_request(input: PostShowArguments) -> WorkspaceRequest {
    workspace_read(
        input.workspace_id,
        WorkspaceOperation::Show {
            item: ItemRef::Post(input.post_id),
        },
    )
}

/// `thread_list`: one List of threads in the area, or the whole workspace without one.
pub(super) fn thread_list_request(input: ThreadListArguments) -> WorkspaceRequest {
    workspace_read(
        input.workspace_id,
        WorkspaceOperation::List {
            query: ListQuery::Threads {
                area_id: input.area_id,
                followed_only: input.followed_only,
            },
            cursor: input.cursor,
            limit: input.limit,
        },
    )
}

/// `post_list`: one List of posts in the workspace, an area or a thread.
pub(super) fn post_list_request(input: PostListArguments) -> WorkspaceRequest {
    workspace_read(
        input.workspace_id,
        WorkspaceOperation::List {
            query: ListQuery::Posts { scope: input.scope },
            cursor: input.cursor,
            limit: input.limit,
        },
    )
}

/// `post_search`: one List of the posts in the scope that contain the text.
pub(super) fn post_search_request(input: PostSearchArguments) -> WorkspaceRequest {
    workspace_read(
        input.workspace_id,
        WorkspaceOperation::List {
            query: ListQuery::SearchPosts {
                scope: input.scope,
                text: input.text,
            },
            cursor: input.cursor,
            limit: input.limit,
        },
    )
}

/// `work_trail_show`: one List of the project's work log, filtered by every given tag.
pub(super) fn work_trail_show_request(input: WorkTrailShowArguments) -> WorkspaceRequest {
    workspace_read(
        input.workspace_id,
        WorkspaceOperation::List {
            query: ListQuery::WorkLog {
                project_id: input.project_id,
                tags: input.tags,
            },
            cursor: input.cursor,
            limit: input.limit,
        },
    )
}

/// A write names its workspace and carries its write ID.
fn workspace_write(
    workspace_id: WorkspaceId,
    request_id: RequestId,
    operation: WorkspaceOperation,
) -> WorkspaceRequest {
    WorkspaceRequest {
        request_id: Some(request_id),
        workspace_id: Some(workspace_id),
        operation,
    }
}

/// `thread_resolve`: one ResolveThread; the reason is the closing post, written in the same
/// step.
pub(super) fn thread_resolve_request(
    input: ThreadResolveArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::ResolveThread {
            thread_id: input.thread_id,
            closing_post: Some(input.reason),
        },
    )
}

/// `thread_leave`: one LeaveThread.
pub(super) fn thread_leave_request(
    input: ThreadLeaveArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::LeaveThread {
            thread_id: input.thread_id,
        },
    )
}

/// `thread_post`: one ThreadPost; the link keeps it in the outbox for the next minute mark.
pub(super) fn thread_post_request(
    input: ThreadPostArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::ThreadPost {
            thread_id: input.thread_id,
            body: input.body,
            addressees: input.addressees,
        },
    )
}

/// `thread_create`: one CreateThread, applied at once; its body is the thread's first post.
pub(super) fn thread_create_request(
    input: ThreadCreateArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::CreateThread {
            area_id: input.area_id,
            title: input.title,
            body: input.body,
            addressees: input.addressees,
        },
    )
}

/// `thread_join`: one JoinThread in the given role, applied at once.
pub(super) fn thread_join_request(
    input: ThreadJoinArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::JoinThread {
            thread_id: input.thread_id,
            role: input.role,
        },
    )
}

/// `area_list`: one List of the workspace's areas.
pub(super) fn area_list_request(input: AreaListArguments) -> WorkspaceRequest {
    workspace_read(
        input.workspace_id,
        WorkspaceOperation::List {
            query: ListQuery::Areas {
                include_archived: input.include_archived,
            },
            cursor: input.cursor,
            limit: input.limit,
        },
    )
}

/// `project_list`: one List of the area's projects.
pub(super) fn project_list_request(input: ProjectListArguments) -> WorkspaceRequest {
    workspace_read(
        input.workspace_id,
        WorkspaceOperation::List {
            query: ListQuery::Projects {
                area_id: input.area_id,
            },
            cursor: input.cursor,
            limit: input.limit,
        },
    )
}

/// `area_create`: one CreateArea, applied at once.
pub(super) fn area_create_request(
    input: AreaCreateArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::CreateArea {
            name: input.name,
            description: input.description.into(),
        },
    )
}

/// `project_create`: one CreateProject in an area, applied at once.
pub(super) fn project_create_request(
    input: ProjectCreateArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::CreateProject {
            area_id: input.area_id,
            title: input.title,
            description: input.description.into(),
            lead: input.lead,
        },
    )
}

/// `area_update`: one UpdateArea, applied at once; an omitted description stays as it is.
pub(super) fn area_update_request(
    input: AreaUpdateArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::UpdateArea {
            area_id: input.area_id,
            name: input.name,
            description: input.description.map(Into::into),
        },
    )
}

/// `area_archive`: one ArchiveArea, applied at once.
pub(super) fn area_archive_request(
    input: AreaArchiveArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::ArchiveArea {
            area_id: input.area_id,
        },
    )
}

/// `project_update`: one UpdateProject, applied at once; an omitted description stays as it is.
pub(super) fn project_update_request(
    input: ProjectUpdateArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::UpdateProject {
            project_id: input.project_id,
            title: input.title,
            description: input.description.map(Into::into),
        },
    )
}

/// `project_set_status`: one SetProjectStatus, applied at once.
pub(super) fn project_set_status_request(
    input: ProjectSetStatusArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::SetProjectStatus {
            project_id: input.project_id,
            status: input.status,
        },
    )
}

/// `deliverable_create`: one CreateDeliverable in a project, applied at once.
pub(super) fn deliverable_create_request(
    input: DeliverableCreateArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::CreateDeliverable {
            project_id: input.project_id,
            title: input.title,
        },
    )
}

/// `issue_create`: one CreateIssue in a deliverable, applied at once.
pub(super) fn issue_create_request(
    input: IssueCreateArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::CreateIssue {
            deliverable_id: input.deliverable_id,
            title: input.title,
        },
    )
}

/// `issue_update`: one UpdateIssue, applied at once.
pub(super) fn issue_update_request(
    input: IssueUpdateArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::UpdateIssue {
            issue_id: input.issue_id,
            title: input.title,
        },
    )
}

/// `issue_set_status`: one SetIssueStatus, applied at once.
pub(super) fn issue_set_status_request(
    input: IssueSetStatusArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::SetIssueStatus {
            issue_id: input.issue_id,
            status: input.status,
        },
    )
}

/// `work_trail_add`: one WorkLogAdd, applied at once.
pub(super) fn work_trail_add_request(
    input: WorkTrailAddArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::WorkLogAdd {
            project_id: input.project_id,
            body: input.body,
            tags: input.tags,
            category: input.category,
            supersedes: input.supersedes,
            deliverable_id: input.deliverable_id,
        },
    )
}

/// `inbox_fetch`: one Inbox read of the workspace's, or one thread's, unread changes.
pub(super) fn inbox_fetch_request(input: InboxFetchArguments) -> WorkspaceRequest {
    workspace_read(
        input.workspace_id,
        WorkspaceOperation::Inbox {
            after: input.after,
            limit: input.limit,
            thread_id: input.thread_id,
        },
    )
}

/// `inbox_acknowledge`: one MarkRead of the inbox or one thread through a position.
pub(super) fn inbox_acknowledge_request(
    input: InboxAcknowledgeArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::MarkRead {
            scope: input.scope,
            through: input.through,
        },
    )
}

/// `workspace_list`: one List of the workspace directory. It names no workspace, which
/// Central requires of this query.
pub(super) fn workspace_list_request(input: WorkspaceListArguments) -> WorkspaceRequest {
    WorkspaceRequest {
        request_id: None,
        workspace_id: None,
        operation: WorkspaceOperation::List {
            query: ListQuery::Workspaces {
                include_archived: input.include_archived,
            },
            cursor: input.cursor,
            limit: input.limit,
        },
    }
}

/// `role_project_grant`: one immediate GrantProjectRole.
pub(super) fn role_project_grant_request(
    input: RoleProjectGrantArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::GrantProjectRole {
            project_id: input.project_id,
            role: input.role,
            holder: input.holder,
        },
    )
}

/// `role_project_release`: one immediate ReleaseProjectRole.
pub(super) fn role_project_release_request(
    input: RoleProjectReleaseArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::ReleaseProjectRole {
            project_id: input.project_id,
            role: input.role,
        },
    )
}

/// `role_deliverable_grant`: one immediate GrantDeliverableRole.
pub(super) fn role_deliverable_grant_request(
    input: RoleDeliverableGrantArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::GrantDeliverableRole {
            deliverable_id: input.deliverable_id,
            role: input.role,
            holder: input.holder,
        },
    )
}

/// `role_deliverable_release`: one immediate ReleaseDeliverableRole.
pub(super) fn role_deliverable_release_request(
    input: RoleDeliverableReleaseArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::ReleaseDeliverableRole {
            deliverable_id: input.deliverable_id,
            role: input.role,
        },
    )
}

/// `dependency_add`: one immediate AddDependency.
pub(super) fn dependency_add_request(
    input: DependencyAddArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::AddDependency {
            blocking: input.blocking,
            blocked: input.blocked,
        },
    )
}

/// `dependency_remove`: one immediate RemoveDependency.
pub(super) fn dependency_remove_request(
    input: DependencyRemoveArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::RemoveDependency {
            dependency_id: input.dependency_id,
        },
    )
}

/// `backlog_add`: one immediate AddBacklogItem.
pub(super) fn backlog_add_request(
    input: BacklogAddArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::AddBacklogItem {
            area_id: input.area_id,
            title: input.title,
            description: input.description.into(),
        },
    )
}

/// `backlog_update`: one immediate UpdateBacklogItem.
pub(super) fn backlog_update_request(
    input: BacklogUpdateArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::UpdateBacklogItem {
            item_id: input.item_id,
            title: input.title,
            description: input.description.into(),
        },
    )
}

/// `backlog_remove`: one immediate RemoveBacklogItem.
pub(super) fn backlog_remove_request(
    input: BacklogRemoveArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::RemoveBacklogItem {
            item_id: input.item_id,
        },
    )
}

/// `backlog_close`: one immediate CloseBacklogItem with optional closing reference link.
pub(super) fn backlog_close_request(
    input: BacklogCloseArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::CloseBacklogItem {
            item_id: input.item_id,
            note: input.note.into(),
            link: input.link.map(Into::into),
        },
    )
}

/// `reference_add`: one immediate AddReference.
pub(super) fn reference_add_request(
    input: ReferenceAddArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::AddReference {
            source: input.source,
            target: input.target,
            details: input.details,
        },
    )
}

/// `reference_remove`: one immediate RemoveReference.
pub(super) fn reference_remove_request(
    input: ReferenceRemoveArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::RemoveReference {
            reference_id: input.reference_id,
        },
    )
}

/// `reference_link_add`: one immediate AddLink.
pub(super) fn reference_link_add_request(
    input: ReferenceLinkAddArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::AddLink {
            source: input.source,
            url: input.url,
            title: input.title,
            details: input.details,
        },
    )
}

/// `reference_link_remove`: one immediate RemoveLink.
pub(super) fn reference_link_remove_request(
    input: ReferenceLinkRemoveArguments,
    request_id: RequestId,
) -> WorkspaceRequest {
    workspace_write(
        input.workspace_id,
        request_id,
        WorkspaceOperation::RemoveLink {
            link_id: input.link_id,
        },
    )
}
