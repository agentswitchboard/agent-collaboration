#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Closed answers, typed refusals, and top-level outcomes for Switchboard bot operations.
//! All tagged enums enforce map-only Serde decode to match their JSON Schema objects.
use super::values::{BotInternalSessionState, SwitchboardBotState, deserialize_map_only};
use super::views::{BotApprovalProvenanceView, BotInternalSessionView, SwitchboardBotView};
use crate::workspace_collaboration_wire::CollaborationPageLimit;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{ApprovalRequestId, BotSessionId, RequestId, SwitchboardBotId, WorkspaceId};

/// Every successful answer a Switchboard bot operation can return.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SwitchboardBotAnswer {
    Registered {
        request_id: RequestId,
        bot: Box<SwitchboardBotView>,
    },
    Revoked {
        request_id: RequestId,
        bot: Box<SwitchboardBotView>,
    },
    Bot {
        bot: Box<SwitchboardBotView>,
    },
    BotsListed {
        limit: CollaborationPageLimit,
        after_bot_id: Option<SwitchboardBotId>,
        bots: Vec<SwitchboardBotView>,
        next_after_bot_id: Option<SwitchboardBotId>,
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

impl<'de> Deserialize<'de> for SwitchboardBotAnswer {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            remote = "SwitchboardBotAnswer",
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum Raw {
            Registered {
                request_id: RequestId,
                bot: Box<SwitchboardBotView>,
            },
            Revoked {
                request_id: RequestId,
                bot: Box<SwitchboardBotView>,
            },
            Bot {
                bot: Box<SwitchboardBotView>,
            },
            BotsListed {
                limit: CollaborationPageLimit,
                after_bot_id: Option<SwitchboardBotId>,
                bots: Vec<SwitchboardBotView>,
                next_after_bot_id: Option<SwitchboardBotId>,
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
        struct Wrapper(#[serde(with = "Raw")] SwitchboardBotAnswer);

        let wrapped: Wrapper = deserialize_map_only(input, "a switchboard bot answer object")?;
        Ok(wrapped.0)
    }
}

/// Every domain refusal for Switchboard bot registration, internal sessions, and bot approvals.
/// Empty variants use `{}` so unknown fields are strictly refused on decode.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SwitchboardBotRefusal {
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
        bot_id: SwitchboardBotId,
    },
    BotNotActive {
        bot_id: SwitchboardBotId,
        state: SwitchboardBotState,
    },
    BotAlreadyRevoked {
        bot_id: SwitchboardBotId,
    },
    BotSessionNotFound {
        bot_session_id: BotSessionId,
    },
    BotSessionNotOwnedByBot {
        bot_id: SwitchboardBotId,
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

impl<'de> Deserialize<'de> for SwitchboardBotRefusal {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            remote = "SwitchboardBotRefusal",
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
                bot_id: SwitchboardBotId,
            },
            BotNotActive {
                bot_id: SwitchboardBotId,
                state: SwitchboardBotState,
            },
            BotAlreadyRevoked {
                bot_id: SwitchboardBotId,
            },
            BotSessionNotFound {
                bot_session_id: BotSessionId,
            },
            BotSessionNotOwnedByBot {
                bot_id: SwitchboardBotId,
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
        struct Wrapper(#[serde(with = "Raw")] SwitchboardBotRefusal);

        let wrapped: Wrapper = deserialize_map_only(input, "a switchboard bot refusal object")?;
        Ok(wrapped.0)
    }
}

/// Top-level wire result for a Switchboard bot command.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SwitchboardBotResult {
    Done { answer: SwitchboardBotAnswer },
    Refused { refusal: SwitchboardBotRefusal },
    Conflict {},
    CentralUnavailable {},
    OutcomeUnknown {},
}

impl<'de> Deserialize<'de> for SwitchboardBotResult {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            remote = "SwitchboardBotResult",
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum Raw {
            Done { answer: SwitchboardBotAnswer },
            Refused { refusal: SwitchboardBotRefusal },
            Conflict {},
            CentralUnavailable {},
            OutcomeUnknown {},
        }

        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Wrapper(#[serde(with = "Raw")] SwitchboardBotResult);

        let wrapped: Wrapper = deserialize_map_only(input, "a switchboard bot result object")?;
        Ok(wrapped.0)
    }
}
