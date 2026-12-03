//! Bilateral workspace-collaboration and shared-thread arguments and results exposed by the person link.

pub use central_link_protocol::LinkCallRefusal;
pub use central_link_protocol::person_link_rpc::{
    CollaborationPageLimit, SharedThreadCursor, SharedThreadInvitationView,
    WorkspaceCollaborationAnswer, WorkspaceCollaborationOperation, WorkspaceCollaborationRefusal,
    WorkspaceCollaborationResult, WorkspaceCollaborationState, WorkspaceCollaborationView,
};
pub use workspace_ids::{RequestId, ThreadId, WorkspaceCollaborationId, WorkspaceId};

pub use super::person_link_client::WorkspaceCollaborationOutcome;
