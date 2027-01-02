//! Authorization and outcomes for work crossing the harness boundary.

use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

use crate::{
    AuthorizationTarget, InputId, OwnerIncarnation, PendingTurnResponse, PermissionModeReason,
    ProviderSettingsCatalogRecord, SessionGeneration, SettingApplication, SettingValueId, TurnId,
};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct DispatchAuthorization {
    pub incarnation: OwnerIncarnation,
    pub run: SessionGeneration,
    pub input_id: InputId,
    pub authorization_seq: u64,
    pub target: AuthorizationTarget,
}

impl DispatchAuthorization {
    /// Check the route under the same transport lock as identity comparison
    /// and enqueue. A successful check alone does not authorize a wire send.
    #[must_use]
    pub fn matches_route(&self, run: SessionGeneration, current_turn: Option<TurnId>) -> bool {
        self.run == run
            && match self.target {
                AuthorizationTarget::ExistingTurn { turn } => current_turn == Some(turn),
                AuthorizationTarget::NewTurn | AuthorizationTarget::Session => true,
            }
    }
}

/// The local decision can finish while the peer's effect remains unknown.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WireOutcome<Reply> {
    Confirmed(Reply),
    Refused,
    Unknown,
}

/// Counts for a single completed turn. Input excludes cached reads and writes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TurnTokenUsage {
    pub input_tokens: Option<u64>,
    pub cached_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PromptCompletion {
    pub turn_usage: Option<Box<TurnTokenUsage>>,
    pub stop_reason: StopReason,
    pub local_cause: Option<LocalCause>,
    pub response: String,
}

#[derive(schemars::JsonSchema, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
    Unknown(String),
}

impl StopReason {
    /// Internal stop-reason code emitted when a provider-started turn ends because the provider
    /// became idle (`acp-client-runtime`).
    pub const PROVIDER_IDLE: &'static str = "provider_idle";
    /// Internal stop-reason code emitted when a provider-started turn is superseded by a next
    /// turn (`provider-session-machines`).
    pub const PROVIDER_STARTED_NEXT_TURN: &'static str = "provider_started_next_turn";
}

#[derive(schemars::JsonSchema, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LocalCause {
    OutputOverflow,
    Other(String),
}

/// Correlation for a coded reply, with no provider-controlled message text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProviderWireFailure {
    pub kind: ProviderWireFailureKind,
    pub code: i64,
    pub correlation_id: Uuid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderWireFailureKind {
    QuotaExhausted,
    QuotaInspectionUnavailable,
    AuthenticationRequired,
    SessionNotFound,
    /// The agent lost the open session while it worked on the prompt.
    SessionLostDuringTurn,
    ResourceNotFound,
    UnsupportedMethod,
    InvalidParams,
    RequestCancelled,
    /// A refusal that the program's own behaviour recognised, in the Router's words.
    Recognized {
        explanation: &'static str,
    },
    Rejected,
    RestoreFailed,
    RestoreRefused,
}

impl ProviderWireFailure {
    /// Whether the agent no longer has the session open that this prompt was for.
    #[must_use]
    pub const fn lost_the_open_session(self) -> bool {
        matches!(
            self.kind,
            ProviderWireFailureKind::SessionNotFound
                | ProviderWireFailureKind::SessionLostDuringTurn
        )
    }

    #[must_use]
    pub const fn definitely_no_effect(self) -> bool {
        matches!(
            self.kind,
            ProviderWireFailureKind::QuotaExhausted
                | ProviderWireFailureKind::AuthenticationRequired
                | ProviderWireFailureKind::SessionNotFound
                | ProviderWireFailureKind::ResourceNotFound
                | ProviderWireFailureKind::UnsupportedMethod
                | ProviderWireFailureKind::InvalidParams
                | ProviderWireFailureKind::Recognized { .. }
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CancelDrainReport {
    Drained,
    Expired { pending: Vec<PendingTurnResponse> },
}

impl CancelDrainReport {
    pub const EXPIRED_SUMMARY: &'static str =
        "cancel sent; some pending approval replies may reach the harness after it";
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FastReadback {
    NotOffered,
    Off,
    On {
        application: SettingApplication,
        input: InputId,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DispatchResult {
    CancelDrainFinished(DispatchAuthorization),
    CancelTaken {
        authorization: DispatchAuthorization,
        drain: CancelDrainReport,
    },
    Taken(DispatchAuthorization),
    /// The only acknowledgement this harness provides. No turn or effect is confirmed.
    Received(DispatchAuthorization),
    /// One response settles a primary prompt and at most one steer from the same
    /// active turn and generation. The steer must still be awaiting its own result.
    /// Multiple credits, a separately settled steer, or a mismatched turn or
    /// generation cause the controller to reject the whole response as `IgnoredLate`.
    /// A confirmed steer on a refused primary also yields `IgnoredLate` because
    /// refusal guarantees the prompt had no remote effect.
    InputsFinished {
        primary: DispatchAuthorization,
        outcome: WireOutcome<PromptCompletion>,
        credited: Vec<(DispatchAuthorization, WireOutcome<()>)>,
    },
    Revoked(DispatchAuthorization),
    AlreadyTaken(DispatchAuthorization),
    PromptRequired {
        authorization: DispatchAuthorization,
        replacement_turn: TurnId,
    },
    DefinitelyUnsent(DispatchAuthorization),
    StaleTarget(DispatchAuthorization),
    PromptFinished {
        authorization: DispatchAuthorization,
        outcome: WireOutcome<PromptCompletion>,
    },
    PromptFailed {
        authorization: DispatchAuthorization,
        failure: ProviderWireFailure,
    },
    SteerFinished {
        authorization: DispatchAuthorization,
        outcome: WireOutcome<()>,
    },
    SteerInvalidReply(DispatchAuthorization),
    SteerNeedsPrompt(DispatchAuthorization),
    /// The agent took nothing in: it waits for the answer to one of its own asks.
    /// The same steer can be taken once that has its answer.
    SteerWaitsForAnswer(DispatchAuthorization),
    SteerStartedNewTurn {
        authorization: DispatchAuthorization,
        turn: TurnId,
    },
    SettingFinished {
        authorization: DispatchAuthorization,
        observation: SettingObservation,
    },
    SettingKept {
        authorization: DispatchAuthorization,
        reason: Option<PermissionModeReason>,
    },
}

/// An observed setting result. The controller adds its catalogue operations at ingress.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SettingObservation<Catalogue = ProviderSettingsCatalogRecord> {
    Applied(SettingValueId),
    AppliedWithReadback(Box<SettingReadback<Catalogue>>),
    Refused {
        current: Option<SettingValueId>,
        catalogue: Option<Arc<Catalogue>>,
    },
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingReadback<Catalogue = ProviderSettingsCatalogRecord> {
    pub value: SettingValueId,
    pub catalogue: Arc<Catalogue>,
    pub fast: FastReadback,
    pub mode_reason: Option<PermissionModeReason>,
}
