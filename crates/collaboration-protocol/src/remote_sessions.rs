//! Tool results addressed by enrolled machine, independent of local provider bindings.
use crate::{MessageDelivery, MessageText, OperationId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use switchboard_coordination_ports::remote_session_tools::{
    ListWorkspaceSessionsReply, PersonSessionPageLimit, PromptRemoteSessionRefusal,
    RemoteSessionAction, SavedSessionState, SessionAccessRefusal, WorkspaceSessionCursor,
    WorkspaceSessionWindow,
};
pub use workspace_ids::{MachineId, SessionId, SessionRef};

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceSessionsInput {
    pub caller_session_id: Option<crate::SessionId>,
    pub machine_id: Option<MachineId>,
    pub workspace_id: Option<workspace_ids::WorkspaceId>,
    #[serde(default)]
    pub mode: WorkspaceSessionWindow,
    #[serde(default)]
    pub limit: PersonSessionPageLimit,
    pub cursor: Option<WorkspaceSessionCursor>,
}

pub struct RemotePromptInput {
    pub target: SessionRef,
    pub operation_id: OperationId,
    pub text: MessageText,
    pub delivery: MessageDelivery,
    pub effort: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RemotePromptResult {
    RemoteCompleted {
        target: SessionRef,
        operation_id: OperationId,
        stop_reason: String,
        response: String,
    },
    RemoteSteered {
        target: SessionRef,
        operation_id: OperationId,
        turn_approver: Option<String>,
    },
    RemotePending {
        target: SessionRef,
        operation_id: OperationId,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RemoteControlResult {
    RemoteSaved {
        target: SessionRef,
        state: SavedSessionState,
        target_notified: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RemoteSessionError {
    AuthenticationRequired,
    Unavailable,
    Refused { reason: SessionAccessRefusal },
    PromptRefused { reason: PromptRemoteSessionRefusal },
    OutputLimitExceeded,
    OutputUnavailable { reason: String },
    OutcomeUnknown,
    Failed { message: String },
    InvalidReply,
}
