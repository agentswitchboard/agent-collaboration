#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Canonical value objects on the Workspace bot wire (`workspace-collaboration/DEL-02`, `R3`, `M2`, `D2`).
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::marker::PhantomData;

/// Deserialize strictly from a Serde map (JSON object), rejecting positional arrays and scalars.
pub(super) fn deserialize_map_only<'de, D, T>(
    deserializer: D,
    expecting: &'static str,
) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct MapOnlyVisitor<T> {
        expecting: &'static str,
        marker: PhantomData<T>,
    }

    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for MapOnlyVisitor<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str(self.expecting)
        }

        fn visit_map<M: serde::de::MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }

    deserializer.deserialize_map(MapOnlyVisitor {
        expecting,
        marker: PhantomData,
    })
}

/// Permitted internal runtime harnesses for a registered Workspace bot (`D2`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceBotHarnessKind {
    PiDurable,
    OssHarness,
}

impl WorkspaceBotHarnessKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PiDurable => "pi_durable",
            Self::OssHarness => "oss_harness",
        }
    }

    #[must_use]
    pub fn from_stored(stored: &str) -> Option<Self> {
        match stored {
            "pi_durable" => Some(Self::PiDurable),
            "oss_harness" => Some(Self::OssHarness),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for WorkspaceBotHarnessKind {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        struct HarnessVisitor;

        impl serde::de::Visitor<'_> for HarnessVisitor {
            type Value = WorkspaceBotHarnessKind;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a workspace bot harness kind (pi_durable or oss_harness)")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                WorkspaceBotHarnessKind::from_stored(value)
                    .ok_or_else(|| E::unknown_variant(value, &["pi_durable", "oss_harness"]))
            }
        }

        input.deserialize_str(HarnessVisitor)
    }
}

/// Harness submitted on `RegisterBot`. Includes `ExternalWebhook` so external webhook registration
/// attempts cross the wire cleanly and are refused explicitly by the domain rule with
/// `ExternalWebhookBotNotAllowed`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BotHarnessSubmission {
    PiDurable,
    OssHarness,
    ExternalWebhook,
}

impl BotHarnessSubmission {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PiDurable => "pi_durable",
            Self::OssHarness => "oss_harness",
            Self::ExternalWebhook => "external_webhook",
        }
    }

    #[must_use]
    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            "pi_durable" => Some(Self::PiDurable),
            "oss_harness" => Some(Self::OssHarness),
            "external_webhook" => Some(Self::ExternalWebhook),
            _ => None,
        }
    }
}

impl From<WorkspaceBotHarnessKind> for BotHarnessSubmission {
    fn from(kind: WorkspaceBotHarnessKind) -> Self {
        match kind {
            WorkspaceBotHarnessKind::PiDurable => Self::PiDurable,
            WorkspaceBotHarnessKind::OssHarness => Self::OssHarness,
        }
    }
}

impl<'de> Deserialize<'de> for BotHarnessSubmission {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        struct SubmissionVisitor;

        impl serde::de::Visitor<'_> for SubmissionVisitor {
            type Value = BotHarnessSubmission;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(
                    "a bot harness submission (pi_durable, oss_harness, or external_webhook)",
                )
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                BotHarnessSubmission::from_wire(value).ok_or_else(|| {
                    E::unknown_variant(value, &["pi_durable", "oss_harness", "external_webhook"])
                })
            }
        }

        input.deserialize_str(SubmissionVisitor)
    }
}

/// Lifecycle state of one registered Workspace bot (`actor_workspace_bots.bot_state`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceBotState {
    Active,
    Revoked,
}

impl WorkspaceBotState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Revoked => "revoked",
        }
    }

    #[must_use]
    pub fn from_stored(stored: &str) -> Option<Self> {
        match stored {
            "active" => Some(Self::Active),
            "revoked" => Some(Self::Revoked),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for WorkspaceBotState {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        struct StateVisitor;

        impl serde::de::Visitor<'_> for StateVisitor {
            type Value = WorkspaceBotState;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a workspace bot state (active or revoked)")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                WorkspaceBotState::from_stored(value)
                    .ok_or_else(|| E::unknown_variant(value, &["active", "revoked"]))
            }
        }

        input.deserialize_str(StateVisitor)
    }
}

/// Lifecycle state of one internal Workspace bot session (`workspace_bot_internal_sessions.session_state`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BotInternalSessionState {
    Active,
    Ended,
}

impl BotInternalSessionState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Ended => "ended",
        }
    }

    #[must_use]
    pub fn from_stored(stored: &str) -> Option<Self> {
        match stored {
            "active" => Some(Self::Active),
            "ended" => Some(Self::Ended),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for BotInternalSessionState {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        struct StateVisitor;

        impl serde::de::Visitor<'_> for StateVisitor {
            type Value = BotInternalSessionState;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a bot internal session state (active or ended)")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                BotInternalSessionState::from_stored(value)
                    .ok_or_else(|| E::unknown_variant(value, &["active", "ended"]))
            }
        }

        input.deserialize_str(StateVisitor)
    }
}

/// Runtime approval origin kind (`M2`). Distinguishes workspace-anchored Workspace bots
/// (`machine_id = None`) from machine-anchored sessions (`machine_id = Some(...)`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalOriginKind {
    WorkspaceBot,
    MachineSession,
}

impl ApprovalOriginKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WorkspaceBot => "workspace_bot",
            Self::MachineSession => "machine_session",
        }
    }

    #[must_use]
    pub fn from_stored(stored: &str) -> Option<Self> {
        match stored {
            "workspace_bot" => Some(Self::WorkspaceBot),
            "machine_session" => Some(Self::MachineSession),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for ApprovalOriginKind {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        struct OriginVisitor;

        impl serde::de::Visitor<'_> for OriginVisitor {
            type Value = ApprovalOriginKind;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an approval origin kind (workspace_bot or machine_session)")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                ApprovalOriginKind::from_stored(value)
                    .ok_or_else(|| E::unknown_variant(value, &["workspace_bot", "machine_session"]))
            }
        }

        input.deserialize_str(OriginVisitor)
    }
}

/// State of a Workspace-bot approval request (`workspace_bot_approval_requests.state`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BotApprovalState {
    Waiting,
}

impl BotApprovalState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
        }
    }

    #[must_use]
    pub fn from_stored(stored: &str) -> Option<Self> {
        match stored {
            "waiting" => Some(Self::Waiting),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for BotApprovalState {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        struct StateVisitor;

        impl serde::de::Visitor<'_> for StateVisitor {
            type Value = BotApprovalState;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a bot approval state (waiting)")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                BotApprovalState::from_stored(value)
                    .ok_or_else(|| E::unknown_variant(value, &["waiting"]))
            }
        }

        input.deserialize_str(StateVisitor)
    }
}
