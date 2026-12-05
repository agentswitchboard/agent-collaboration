#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Closed answers, typed refusals, and top-level outcomes for Workspace bot operations.
//! All tagged enums enforce map-only Serde decode to match their JSON Schema objects.
use super::values::{BotInternalSessionState, WorkspaceBotState, deserialize_map_only};
use super::views::{BotApprovalProvenanceView, BotInternalSessionView, WorkspaceBotView};
use crate::workspace_collaboration_wire::CollaborationPageLimit;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{ApprovalRequestId, BotSessionId, RequestId, WorkspaceBotId, WorkspaceId};

/// Every successful answer a Workspace bot operation can return.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceBotAnswer {
    Registered {
        request_id: RequestId,
        bot: Box<WorkspaceBotView>,
    },
    Revoked {
        request_id: RequestId,
        bot: Box<WorkspaceBotView>,
    },
    Bot {
        bot: Box<WorkspaceBotView>,
    },
    BotsListed {
        limit: CollaborationPageLimit,
        after_bot_id: Option<WorkspaceBotId>,
        bots: Vec<WorkspaceBotView>,
        next_after_bot_id: Option<WorkspaceBotId>,
    },
    InternalSessionStarted {
        request_id: RequestId,
        session: Box<BotInternalSessionView>,
    },
    InternalSessionEnded {
        request_id: RequestId,
        session: Box<BotInternalSessionView>,
    },
    InternalSessionsListed {
        limit: CollaborationPageLimit,
        after_bot_session_id: Option<BotSessionId>,
        sessions: Vec<BotInternalSessionView>,
        next_after_bot_session_id: Option<BotSessionId>,
    },
    ApprovalRaised {
        request_id: RequestId,
        approval: Box<BotApprovalProvenanceView>,
    },
    ApprovalsListed {
        limit: CollaborationPageLimit,
        after_approval_request_id: Option<ApprovalRequestId>,
        approvals: Vec<BotApprovalProvenanceView>,
        next_after_approval_request_id: Option<ApprovalRequestId>,
    },
}

impl<'de> Deserialize<'de> for WorkspaceBotAnswer {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            remote = "WorkspaceBotAnswer",
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum Raw {
            Registered {
                request_id: RequestId,
                bot: Box<WorkspaceBotView>,
            },
            Revoked {
                request_id: RequestId,
                bot: Box<WorkspaceBotView>,
            },
            Bot {
                bot: Box<WorkspaceBotView>,
            },
            BotsListed {
                limit: CollaborationPageLimit,
                after_bot_id: Option<WorkspaceBotId>,
                bots: Vec<WorkspaceBotView>,
                next_after_bot_id: Option<WorkspaceBotId>,
            },
            InternalSessionStarted {
                request_id: RequestId,
                session: Box<BotInternalSessionView>,
            },
            InternalSessionEnded {
                request_id: RequestId,
                session: Box<BotInternalSessionView>,
            },
            InternalSessionsListed {
                limit: CollaborationPageLimit,
                after_bot_session_id: Option<BotSessionId>,
                sessions: Vec<BotInternalSessionView>,
                next_after_bot_session_id: Option<BotSessionId>,
            },
            ApprovalRaised {
                request_id: RequestId,
                approval: Box<BotApprovalProvenanceView>,
            },
            ApprovalsListed {
                limit: CollaborationPageLimit,
                after_approval_request_id: Option<ApprovalRequestId>,
                approvals: Vec<BotApprovalProvenanceView>,
                next_after_approval_request_id: Option<ApprovalRequestId>,
            },
        }

        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Wrapper(#[serde(with = "Raw")] WorkspaceBotAnswer);

        let wrapped: Wrapper = deserialize_map_only(input, "a workspace bot answer object")?;
        Ok(wrapped.0)
    }
}

/// Every domain refusal for Workspace bot registration, internal sessions, and bot approvals.
/// Empty variants use `{}` so unknown fields are strictly refused on decode.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceBotRefusal {
    PersonCallerRequired {},
    ExternalWebhookBotNotAllowed {},
    HomeWorkspaceRequired {},
    MultipleHomeWorkspacesNotAllowed {
        count: u32,
    },
    WorkspaceNotFound {
        workspace_id: WorkspaceId,
    },
    BotNotFound {
        bot_id: WorkspaceBotId,
    },
    BotNotActive {
        bot_id: WorkspaceBotId,
        state: WorkspaceBotState,
    },
    BotAlreadyRevoked {
        bot_id: WorkspaceBotId,
    },
    BotSessionNotFound {
        bot_session_id: BotSessionId,
    },
    BotSessionNotOwnedByBot {
        bot_id: WorkspaceBotId,
        bot_session_id: BotSessionId,
    },
    BotSessionAlreadyEnded {
        bot_session_id: BotSessionId,
    },
    BotSessionNotActive {
        bot_session_id: BotSessionId,
        state: BotInternalSessionState,
    },
    RequestIdReused {},
}

impl<'de> Deserialize<'de> for WorkspaceBotRefusal {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            remote = "WorkspaceBotRefusal",
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum Raw {
            PersonCallerRequired {},
            ExternalWebhookBotNotAllowed {},
            HomeWorkspaceRequired {},
            MultipleHomeWorkspacesNotAllowed {
                count: u32,
            },
            WorkspaceNotFound {
                workspace_id: WorkspaceId,
            },
            BotNotFound {
                bot_id: WorkspaceBotId,
            },
            BotNotActive {
                bot_id: WorkspaceBotId,
                state: WorkspaceBotState,
            },
            BotAlreadyRevoked {
                bot_id: WorkspaceBotId,
            },
            BotSessionNotFound {
                bot_session_id: BotSessionId,
            },
            BotSessionNotOwnedByBot {
                bot_id: WorkspaceBotId,
                bot_session_id: BotSessionId,
            },
            BotSessionAlreadyEnded {
                bot_session_id: BotSessionId,
            },
            BotSessionNotActive {
                bot_session_id: BotSessionId,
                state: BotInternalSessionState,
            },
            RequestIdReused {},
        }

        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Wrapper(#[serde(with = "Raw")] WorkspaceBotRefusal);

        let wrapped: Wrapper = deserialize_map_only(input, "a workspace bot refusal object")?;
        Ok(wrapped.0)
    }
}

/// Top-level wire result for a Workspace bot command.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceBotResult {
    Done { answer: WorkspaceBotAnswer },
    Refused { refusal: WorkspaceBotRefusal },
    Conflict {},
    CentralUnavailable {},
    OutcomeUnknown {},
}

impl<'de> Deserialize<'de> for WorkspaceBotResult {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            remote = "WorkspaceBotResult",
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum Raw {
            Done { answer: WorkspaceBotAnswer },
            Refused { refusal: WorkspaceBotRefusal },
            Conflict {},
            CentralUnavailable {},
            OutcomeUnknown {},
        }

        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Wrapper(#[serde(with = "Raw")] WorkspaceBotResult);

        let wrapped: Wrapper = deserialize_map_only(input, "a workspace bot result object")?;
        Ok(wrapped.0)
    }
}
