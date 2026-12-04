#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Wire contract for first-class Switchboard bots (`actor_switchboard_bots`), isolated internal
//! bot sessions, and workspace-anchored bot approval provenance (`workspace-collaboration/DEL-02`,
//! `R3`, `M2`, `D2`).
use crate::workspace_collaboration_wire::{CollaborationCaller, CollaborationPageLimit};
use crate::{PostText, ResourceName};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{ApprovalRequestId, BotSessionId, RequestId, SwitchboardBotId, WorkspaceId};

mod answers;
mod values;
mod views;

pub use answers::{SwitchboardBotAnswer, SwitchboardBotRefusal, SwitchboardBotResult};
pub use values::{
    ApprovalOriginKind, BotApprovalState, BotHarnessSubmission, BotInternalSessionState,
    SwitchboardBotHarnessKind, SwitchboardBotState,
};
pub use views::{
    BotApprovalProvenanceView, BotApprovalProvenanceViewError, BotApprovalProvenanceViewParts,
    BotInternalSessionView, BotInternalSessionViewError, BotInternalSessionViewParts,
    SwitchboardBotView, SwitchboardBotViewError, SwitchboardBotViewParts,
};

/// One Switchboard-bot command crossing into Central.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SwitchboardBotCommand {
    pub caller: CollaborationCaller,
    pub operation: SwitchboardBotOperation,
}

impl<'de> Deserialize<'de> for SwitchboardBotCommand {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            remote = "SwitchboardBotCommand",
            rename_all = "camelCase",
            deny_unknown_fields
        )]
        struct Raw {
            caller: CollaborationCaller,
            operation: SwitchboardBotOperation,
        }

        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Wrapper(#[serde(with = "Raw")] SwitchboardBotCommand);

        let wrapped: Wrapper =
            values::deserialize_map_only(input, "a switchboard bot command object")?;
        Ok(wrapped.0)
    }
}

/// Operations managing Switchboard bots, their isolated internal sessions, and bot approvals.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SwitchboardBotOperation {
    RegisterBot {
        request_id: RequestId,
        home_workspaces: Vec<WorkspaceId>,
        display_name: ResourceName,
        harness_kind: BotHarnessSubmission,
    },
    RevokeBot {
        request_id: RequestId,
        bot_id: SwitchboardBotId,
    },
    GetBot {
        bot_id: SwitchboardBotId,
    },
    ListBots {
        #[serde(default)]
        workspace_id: Option<WorkspaceId>,
        #[serde(default)]
        state: Option<SwitchboardBotState>,
        #[serde(default)]
        limit: CollaborationPageLimit,
        #[serde(default)]
        after_bot_id: Option<SwitchboardBotId>,
    },
    StartInternalSession {
        request_id: RequestId,
        bot_id: SwitchboardBotId,
    },
    EndInternalSession {
        request_id: RequestId,
        bot_id: SwitchboardBotId,
        bot_session_id: BotSessionId,
    },
    ListInternalSessions {
        bot_id: SwitchboardBotId,
        #[serde(default)]
        limit: CollaborationPageLimit,
        #[serde(default)]
        after_bot_session_id: Option<BotSessionId>,
    },
    RaiseBotApproval {
        request_id: RequestId,
        bot_id: SwitchboardBotId,
        #[serde(default)]
        bot_session_id: Option<BotSessionId>,
        summary: PostText,
    },
    ListBotApprovals {
        #[serde(default)]
        bot_id: Option<SwitchboardBotId>,
        #[serde(default)]
        workspace_id: Option<WorkspaceId>,
        #[serde(default)]
        limit: CollaborationPageLimit,
        #[serde(default)]
        after_approval_request_id: Option<ApprovalRequestId>,
    },
}

impl SwitchboardBotOperation {
    /// Returns the idempotency `request_id` for mutating operations, or `None` for read operations.
    #[must_use]
    pub fn mutation_request_id(&self) -> Option<&RequestId> {
        match self {
            Self::RegisterBot { request_id, .. }
            | Self::RevokeBot { request_id, .. }
            | Self::StartInternalSession { request_id, .. }
            | Self::EndInternalSession { request_id, .. }
            | Self::RaiseBotApproval { request_id, .. } => Some(request_id),
            Self::GetBot { .. }
            | Self::ListBots { .. }
            | Self::ListInternalSessions { .. }
            | Self::ListBotApprovals { .. } => None,
        }
    }
}

impl<'de> Deserialize<'de> for SwitchboardBotOperation {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            remote = "SwitchboardBotOperation",
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum Raw {
            RegisterBot {
                request_id: RequestId,
                home_workspaces: Vec<WorkspaceId>,
                display_name: ResourceName,
                harness_kind: BotHarnessSubmission,
            },
            RevokeBot {
                request_id: RequestId,
                bot_id: SwitchboardBotId,
            },
            GetBot {
                bot_id: SwitchboardBotId,
            },
            ListBots {
                #[serde(default)]
                workspace_id: Option<WorkspaceId>,
                #[serde(default)]
                state: Option<SwitchboardBotState>,
                #[serde(default)]
                limit: CollaborationPageLimit,
                #[serde(default)]
                after_bot_id: Option<SwitchboardBotId>,
            },
            StartInternalSession {
                request_id: RequestId,
                bot_id: SwitchboardBotId,
            },
            EndInternalSession {
                request_id: RequestId,
                bot_id: SwitchboardBotId,
                bot_session_id: BotSessionId,
            },
            ListInternalSessions {
                bot_id: SwitchboardBotId,
                #[serde(default)]
                limit: CollaborationPageLimit,
                #[serde(default)]
                after_bot_session_id: Option<BotSessionId>,
            },
            RaiseBotApproval {
                request_id: RequestId,
                bot_id: SwitchboardBotId,
                #[serde(default)]
                bot_session_id: Option<BotSessionId>,
                summary: PostText,
            },
            ListBotApprovals {
                #[serde(default)]
                bot_id: Option<SwitchboardBotId>,
                #[serde(default)]
                workspace_id: Option<WorkspaceId>,
                #[serde(default)]
                limit: CollaborationPageLimit,
                #[serde(default)]
                after_approval_request_id: Option<ApprovalRequestId>,
            },
        }

        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Wrapper(#[serde(with = "Raw")] SwitchboardBotOperation);

        let wrapped: Wrapper =
            values::deserialize_map_only(input, "a switchboard bot operation object")?;
        Ok(wrapped.0)
    }
}

#[cfg(test)]
#[path = "switchboard_bot_wire_test.rs"]
mod tests;

#[cfg(test)]
#[path = "switchboard_bot_wire_schema_test.rs"]
mod schema_tests;
