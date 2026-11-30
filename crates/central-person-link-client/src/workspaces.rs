//! Workspace directory arguments and results exposed by the person link.

pub use central_link_protocol::LinkCallRefusal;
pub use central_link_protocol::person_link_rpc::{
    CreateOrganizationWorkspaceRefusal, CreateOrganizationWorkspaceResult,
    InvalidWorkspaceCreateDescription, InvalidWorkspaceCreateName, OrganizationWorkspace,
    OrganizationWorkspaceState, WorkspaceCreateDescription, WorkspaceCreateName,
};
pub use workspace_ids::RequestId;
