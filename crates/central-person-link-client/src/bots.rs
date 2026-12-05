//! Workspace bot arguments and results exposed by the person link.

pub use central_link_protocol::LinkCallRefusal;
pub use central_link_protocol::person_link_rpc::{
    ApprovalOriginKind, BotApprovalProvenanceView, BotApprovalState, BotHarnessSubmission,
    BotInternalSessionState, BotInternalSessionView, CollaborationPageLimit, PostText,
    ResourceName, WorkspaceBotAnswer, WorkspaceBotHarnessKind, WorkspaceBotOperation,
    WorkspaceBotRefusal, WorkspaceBotResult, WorkspaceBotState, WorkspaceBotView,
};
pub use workspace_ids::{
    ApprovalRequestId, BotSessionId, MachineId, RequestId, WorkspaceBotId, WorkspaceId,
};

pub use super::person_link_client::WorkspaceBotOutcome;
