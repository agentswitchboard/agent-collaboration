//! Workspace-scoped session operations. Caller proofs terminate at Central.
use crate::{SessionRequestProof, session_create_rpc::CreateSessionTarget};
use fleet_identity_protocol::{
    AttachmentGeneration, HarnessKind, OrganizationId, SessionKind, SessionSettlement, SessionTime,
};
pub use fleet_rpc::Envelope;
use fleet_rpc::{IndependentReplyRpc, Rpc};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use workspace_ids::{
    CentralSessionId, MachineId, SessionId, SessionOperationId, SessionRef, WorkspaceId,
};

pub const REMOTE_PROMPT_PART_MAX_BYTES: usize = 128 * 1024;
pub const MAX_CONTROL_SESSION_IDS: usize = 100;

macro_rules! session_rpc {
    ($marker:ident, $target:ty, $request:ty, $reply:ty) => {
        pub struct $marker;
        impl Rpc for $marker {
            type Target = $target;
            type Request = $request;
            type Reply = $reply;
        }
        impl IndependentReplyRpc for $marker {}
    };
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListWorkspaceSessions {
    pub caller_session: SessionRequestProof,
    pub workspace_id: Option<WorkspaceId>,
    pub machine_id: Option<MachineId>,
    #[serde(default)]
    pub mode: WorkspaceSessionWindow,
    #[serde(default)]
    pub limit: crate::person_link_rpc::PersonSessionPageLimit,
    pub cursor: Option<WorkspaceSessionCursor>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceSessionWindow {
    #[default]
    LastThirtyDays,
    All,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceSessionCursor {
    pub workspace_id: WorkspaceId,
    pub machine_id: Option<MachineId>,
    pub mode: WorkspaceSessionWindow,
    pub anchored_at: SessionTime,
    pub registered_at: SessionTime,
    pub central_session_id: CentralSessionId,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceSessionSummary {
    pub machine_id: MachineId,
    pub session_id: SessionId,
    pub central_session_id: CentralSessionId,
    pub agent_program: HarnessKind,
    pub session_kind: SessionKind,
    pub registered_at: SessionTime,
    pub standing: RemoteSessionStanding,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RemoteSessionStanding {
    Active,
    Closed,
    Ended,
    Detached,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum SessionAccessRefusal {
    NotAuthorized {},
    CrossWorkspaceDenied {},
    WorkspaceNotAllowed {},
    NotFound {},
    InvalidCursor {},
    SessionEnded {},
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ListWorkspaceSessionsReply {
    Listed {
        sessions: Vec<WorkspaceSessionSummary>,
        next_cursor: Option<WorkspaceSessionCursor>,
        skipped_rows: u32,
    },
    Refused {
        reason: SessionAccessRefusal,
    },
}
session_rpc!(
    ListWorkspaceSessionsRpc,
    OrganizationId,
    ListWorkspaceSessions,
    ListWorkspaceSessionsReply
);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RemoteSessionAction {
    Close,
    Reopen,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlRemoteSession {
    pub target_machine_id: MachineId,
    pub target_session_id: SessionId,
    pub caller_session: SessionRequestProof,
    pub action: RemoteSessionAction,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ControlRemoteSessionReply {
    Saved {
        state: SavedSessionState,
        target_notified: bool,
    },
    Refused {
        reason: SessionAccessRefusal,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SavedSessionState {
    Open {},
    Closed { closed_at: SessionTime },
}
session_rpc!(
    ControlRemoteSessionRpc,
    OrganizationId,
    ControlRemoteSession,
    ControlRemoteSessionReply
);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadMachineSessionControlState {
    #[schemars(length(min = 1, max = 100))]
    central_session_ids: Vec<CentralSessionId>,
}

impl ReadMachineSessionControlState {
    pub fn new(ids: Vec<CentralSessionId>) -> Result<Self, &'static str> {
        if !(1..=MAX_CONTROL_SESSION_IDS).contains(&ids.len()) {
            return Err("expected 1 to 100 Central session IDs");
        }
        Ok(Self {
            central_session_ids: ids,
        })
    }

    #[must_use]
    pub fn central_session_ids(&self) -> &[CentralSessionId] {
        &self.central_session_ids
    }
}

impl<'de> Deserialize<'de> for ReadMachineSessionControlState {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            central_session_ids: Vec<CentralSessionId>,
        }
        let fields: Fields = crate::link_typed_calls::named_map(input)?;
        Self::new(fields.central_session_ids).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadMachineSessionControlStateReply {
    pub states: Vec<SessionControlObservation>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionControlObservation {
    pub central_session_id: CentralSessionId,
    pub state: MachineSessionControlState,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MachineSessionControlState {
    Open {
        agent_session_id: SessionId,
        attachment_generation: AttachmentGeneration,
    },
    Closed {
        agent_session_id: SessionId,
        attachment_generation: AttachmentGeneration,
        closed_at: SessionTime,
    },
    Ended {
        agent_session_id: SessionId,
        attachment_generation: AttachmentGeneration,
        settlement: SessionSettlement,
    },
    NotFound {},
    Unreadable {},
}
session_rpc!(
    ReadMachineSessionControlStateRpc,
    OrganizationId,
    ReadMachineSessionControlState,
    ReadMachineSessionControlStateReply
);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlSession {
    pub scope: ControlSessionScope,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ControlSessionScope {
    Single {
        target_session_id: SessionId,
        central_session_id: CentralSessionId,
    },
    FullSync {},
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum ControlSessionReply {
    Synced {},
    Failed {},
}
session_rpc!(
    ControlSessionRpc,
    CreateSessionTarget,
    ControlSession,
    ControlSessionReply
);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String")]
pub struct RemotePromptPart(String);

impl TryFrom<String> for RemotePromptPart {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        if text.len() > REMOTE_PROMPT_PART_MAX_BYTES {
            return Err("remote prompt part exceeds 128 KiB");
        }
        Ok(Self(text))
    }
}

impl RemotePromptPart {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RemotePromptPayload {
    Inline { text: RemotePromptPart },
    Staged { total_bytes: u32, sha512: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RemotePromptDelivery {
    Auto,
    Queue,
    Steer,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PromptRemoteSessionRefusal {
    NotAuthorized {},
    CrossWorkspaceDenied {},
    WorkspaceNotAllowed {},
    NotFound {},
    MachineOffline {},
    MachineRequiresUpdate { machine_label: String },
    StagedPromptMissing {},
    InvalidPayload {},
    OperationConflict {},
    SessionClosed {},
    SessionEnded {},
    NotManagedSession {},
    InvalidSetting {},
    Unavailable {},
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StageRemotePromptPart {
    pub caller_session: SessionRequestProof,
    pub target_machine_id: MachineId,
    pub target_session_id: SessionId,
    pub operation_id: SessionOperationId,
    pub offset: u32,
    pub chunk: RemotePromptPart,
    pub total_bytes: u32,
    pub sha512: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StagePromptPart {
    pub caller_central_session_id: CentralSessionId,
    pub operation_id: SessionOperationId,
    pub offset: u32,
    pub chunk: RemotePromptPart,
    pub total_bytes: u32,
    pub sha512: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum StagePromptPartReply {
    Staged {},
    Refused { reason: PromptRemoteSessionRefusal },
}
session_rpc!(
    StageRemotePromptPartRpc,
    OrganizationId,
    StageRemotePromptPart,
    StagePromptPartReply
);
session_rpc!(
    StagePromptPartRpc,
    CreateSessionTarget,
    StagePromptPart,
    StagePromptPartReply
);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PromptRemoteSession {
    pub caller_session: SessionRequestProof,
    pub target_machine_id: MachineId,
    pub target_session_id: SessionId,
    pub operation_id: SessionOperationId,
    pub payload: RemotePromptPayload,
    pub effort: Option<String>,
    pub delivery: RemotePromptDelivery,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PromptSession {
    pub caller_central_session_id: CentralSessionId,
    pub target_session_id: SessionId,
    pub target_standing: RemoteSessionStanding,
    pub operation_id: SessionOperationId,
    pub payload: RemotePromptPayload,
    pub effort: Option<String>,
    pub delivery: RemotePromptDelivery,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RemoteOutputUnavailable {
    HostRestarted,
    NotRetained,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RemotePromptOutcome {
    Steered {
        turn_approver: Option<String>,
    },
    Completed {
        stop_reason: String,
        total_bytes: u32,
        first_chunk: RemotePromptPart,
        next_offset: Option<u32>,
    },
    OutputUnavailable {
        reason: RemoteOutputUnavailable,
    },
    OutputLimitExceeded {},
    OutcomeUnknown {},
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ExecutePromptSessionReply {
    Accepted { operation_id: SessionOperationId },
    Settled { outcome: RemotePromptOutcome },
    Refused { reason: PromptRemoteSessionRefusal },
}
session_rpc!(
    PromptRemoteSessionRpc,
    OrganizationId,
    PromptRemoteSession,
    ExecutePromptSessionReply
);
session_rpc!(
    PromptSessionRpc,
    CreateSessionTarget,
    PromptSession,
    ExecutePromptSessionReply
);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadRemotePromptPart {
    pub caller_session: SessionRequestProof,
    pub target_machine_id: MachineId,
    pub target_session_id: SessionId,
    pub operation_id: SessionOperationId,
    pub offset: u32,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadPromptPart {
    pub caller_central_session_id: CentralSessionId,
    pub operation_id: SessionOperationId,
    pub offset: u32,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReadPromptPartReply {
    Part {
        chunk: RemotePromptPart,
        offset: u32,
        total_bytes: u32,
        next_offset: Option<u32>,
    },
    OutputUnavailable {
        reason: RemoteOutputUnavailable,
    },
    Refused {
        reason: PromptRemoteSessionRefusal,
    },
}
session_rpc!(
    ReadRemotePromptPartRpc,
    OrganizationId,
    ReadRemotePromptPart,
    ReadPromptPartReply
);
session_rpc!(
    ReadPromptPartRpc,
    CreateSessionTarget,
    ReadPromptPart,
    ReadPromptPartReply
);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportRemotePromptOutcome {
    pub operation_id: SessionOperationId,
    pub target_session_id: SessionId,
    pub caller_central_session_id: CentralSessionId,
    pub outcome: RemotePromptOutcome,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReportRemotePromptOutcomeReply {
    Delivered {},
    CallerNotReached {},
    NotAuthorized {},
    CrossWorkspaceDenied {},
}
session_rpc!(
    ReportRemotePromptOutcomeRpc,
    OrganizationId,
    ReportRemotePromptOutcome,
    ReportRemotePromptOutcomeReply
);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeliverRemotePromptOutcome {
    pub operation_id: SessionOperationId,
    pub target: SessionRef,
    pub outcome: RemotePromptOutcome,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum DeliverRemotePromptOutcomeReply {
    Delivered {},
    TargetMismatch {},
}
session_rpc!(
    DeliverRemotePromptOutcomeRpc,
    CreateSessionTarget,
    DeliverRemotePromptOutcome,
    DeliverRemotePromptOutcomeReply
);

#[cfg(test)]
#[path = "session_remote_ops_rpc_test.rs"]
mod tests;
