//! Each Central-backed tool's inputs mapped to its one request: no lookups, no extra calls.
use collaboration_protocol::central_tool_port::{ItemRef, WorkspaceOperation, WorkspaceRequest};
use collaboration_protocol::workspace_tools::{
    PostShowArguments, ProjectShowArguments, ThreadShowArguments, WorkspaceId,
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
