use super::{
    WorkspaceBotOperation, WorkspaceBotResult, WorkspaceCollaborationOperation,
    WorkspaceCollaborationResult,
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{IndependentReplyRpc, Rpc};
pub struct WorkspaceCollaborationRpc;

impl IndependentReplyRpc for WorkspaceCollaborationRpc {}

impl Rpc for WorkspaceCollaborationRpc {
    type Target = OrganizationId;
    type Request = WorkspaceCollaborationOperation;
    type Reply = Box<WorkspaceCollaborationResult>;
}

pub struct WorkspaceBotRpc;

impl IndependentReplyRpc for WorkspaceBotRpc {}

impl Rpc for WorkspaceBotRpc {
    type Target = OrganizationId;
    type Request = WorkspaceBotOperation;
    type Reply = Box<WorkspaceBotResult>;
}
