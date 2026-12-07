//! Workspace directory arguments and results exposed by the person link.

pub use central_link_protocol::LinkCallRefusal;
pub use central_link_protocol::person_link_rpc::{
    CallerWorkspaceMembership, CreateOrganizationWorkspaceRefusal,
    CreateOrganizationWorkspaceResult, InvalidWorkspaceCreateDescription,
    InvalidWorkspaceCreateName, OrganizationWorkspace, OrganizationWorkspaceListEntry,
    OrganizationWorkspaceState, WorkspaceCreateDescription, WorkspaceCreateName,
};
pub use workspace_ids::RequestId;
