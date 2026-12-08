//! Workspace membership arguments and results exposed by the person link
//! (`workspace-collaboration/DEL-04`).

pub use central_link_protocol::LinkCallRefusal;
pub use central_link_protocol::person_link_rpc::{
    MembershipCursor, PersonWorkspacePageLimit, WorkspaceMemberRecord, WorkspaceMembershipRefusal,
    WorkspaceMembershipReply, WorkspaceMembershipRequest,
};
pub use workspace_ids::{MembershipId, PersonId, RequestId, WorkspaceId};
pub use workspace_model::workspace_membership::{
    MembershipAddedVia, MembershipState, WorkspaceRole,
};

pub use super::person_link_client::{WorkspaceMembershipOutcome, write_operation_id};
