//! Switchboard bot arguments and results exposed by the person link.

pub use central_link_protocol::LinkCallRefusal;
pub use central_link_protocol::person_link_rpc::{
    ApprovalOriginKind, BotApprovalProvenanceView, BotApprovalState, BotHarnessSubmission,
    BotInternalSessionState, BotInternalSessionView, CollaborationPageLimit, PostText,
    ResourceName, SwitchboardBotAnswer, SwitchboardBotHarnessKind, SwitchboardBotOperation,
    SwitchboardBotRefusal, SwitchboardBotResult, SwitchboardBotState, SwitchboardBotView,
};
pub use workspace_ids::{
    ApprovalRequestId, BotSessionId, MachineId, RequestId, SwitchboardBotId, WorkspaceId,
};

pub use super::person_link_client::SwitchboardBotOutcome;
