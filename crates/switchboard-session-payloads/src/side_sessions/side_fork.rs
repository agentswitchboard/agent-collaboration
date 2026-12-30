//! Outcomes shared by the side session owner, its receipt store and the client.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{SessionReadAddress, SideLeaseId, WorkspaceId};

pub const SIDE_TTL_SECONDS: u32 = 600;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SideSessionState {
    Active,
    Keeping,
    Kept,
    Disposed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SideForkRefusalReason {
    NotOfferedByAgent,
    ParentNotOpen,
    ParentIsEphemeral,
    ChatNotLoaded,
    Busy,
    NotPermitted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SideForkFailureReason {
    ProviderFailed,
    EndedUnknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SideKeepRefusalReason {
    NotFound,
    WrongLease,
    AlreadyDisposed,
    NotEphemeral,
    RegistrationFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SideDisposeRefusalReason {
    KeepInProgress,
    NotFound,
    WrongLease,
    Kept,
    NotEphemeral,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SideForkReply {
    Opened {
        child: SessionReadAddress,
        parent: SessionReadAddress,
        lease_id: SideLeaseId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_id: Option<WorkspaceId>,
        expires_in_seconds: u32,
    },
    Refused {
        reason: SideForkRefusalReason,
    },
    Failed {
        reason: SideForkFailureReason,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "camelCase", deny_unknown_fields)]
pub enum SideKeepReply {
    OutcomeUnknown {},
    Kept { session: SessionReadAddress },
    Refused { reason: SideKeepRefusalReason },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "camelCase", deny_unknown_fields)]
pub enum SideDisposeReply {
    Disposed {},
    Refused { reason: SideDisposeRefusalReason },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SideStatusReply {
    ForkFailed {
        reason: SideForkFailureReason,
    },
    KeepPending {
        child: SessionReadAddress,
    },
    ForkOpened {
        child: SessionReadAddress,
        parent: SessionReadAddress,
        lease_id: SideLeaseId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_id: Option<WorkspaceId>,
        expires_in_seconds: u32,
        state: SideSessionState,
    },
    Kept {
        session: SessionReadAddress,
    },
    Disposed {},
    Refused {
        reason: String,
    },
    Unknown {},
}
