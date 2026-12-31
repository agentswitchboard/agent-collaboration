//! Publications, replies and refusal reasons from one session owner.
use super::{
    CloseAttempt, InputId, LoadAttempt, ModelFastOutcome, OwnerInput, OwnerSetting,
    PromptCompletion, ProviderSettingsCatalog, ProviderWireFailure, RestoreResult, RestoreVia,
    RevokeReason, RunAttempt, SessionCellRefusal, SessionDeadline, SessionGeneration,
    SessionStoreRequest, SessionWireRequest, SettingValueId, TurnId, TurnOutcome,
};
use std::sync::Arc;
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionPublication {
    ActivityObserved {
        generation: SessionGeneration,
        running: bool,
    },
    Created(SessionGeneration),
    /// The Hub applies history and Idle in the order of owner commits.
    Activated {
        run: RunAttempt<LoadAttempt>,
        via: RestoreVia,
    },
    Closed(SessionGeneration),
    Unloaded(SessionGeneration),
    TurnStarted {
        generation: SessionGeneration,
        turn: TurnId,
        input: InputId,
    },
    TurnEnded {
        generation: SessionGeneration,
        turn: TurnId,
        outcome: TurnOutcome,
        idle: bool,
    },
    PreviousTurnEnded {
        generation: SessionGeneration,
        turn: TurnId,
        outcome: TurnOutcome,
    },
    SettingObserved {
        setting: OwnerSetting,
        value: SettingValueId,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RemoteEffect {
    None,
    Applied,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseOutcome {
    Confirmed,
    RouterOnly,
    DrainExpired,
    NotEnqueued,
    RefusedLive,
    RefusedLoading,
    OutcomeUnknown,
}

impl CloseOutcome {
    #[must_use]
    pub const fn remote_effect(self) -> RemoteEffect {
        match self {
            Self::Confirmed => RemoteEffect::Applied,
            Self::RouterOnly
            | Self::DrainExpired
            | Self::NotEnqueued
            | Self::RefusedLive
            | Self::RefusedLoading => RemoteEffect::None,
            Self::OutcomeUnknown => RemoteEffect::Unknown,
        }
    }

    #[must_use]
    pub const fn locally_retired(self) -> bool {
        !matches!(self, Self::RefusedLive)
    }

    #[must_use]
    pub const fn human_phrase(self) -> &'static str {
        match self {
            Self::Confirmed => "closed",
            Self::RouterOnly => {
                "closed by the Router; this harness has no close, so it wasn't told"
            }
            Self::DrainExpired => {
                "the close wasn't sent because the running turn didn't stop in time; the Router released the session locally, and the harness may still be running that turn"
            }
            Self::NotEnqueued => {
                "the Router couldn't send the close; it released the session locally (the harness wasn't told), and you can restore it"
            }
            Self::RefusedLive => "the close was refused; the session is still open",
            Self::RefusedLoading => {
                "the close was refused while the session was loading; the Router released it locally, and you can restore it"
            }
            Self::OutcomeUnknown => {
                "the close may or may not have reached the harness; the Router released the session locally, and you can restore it"
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session_owner) enum RestoreFailureStage {
    Setup,
    Wire,
    Preparation,
    Closed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionOwnerReply {
    RestoreFinished(RestoreResult),
    CloseFinished {
        run: RunAttempt<CloseAttempt>,
        outcome: CloseOutcome,
    },
    InputFinished {
        input: OwnerInput,
        remote: RemoteEffect,
    },
    PromptCompleted {
        input: OwnerInput,
        completion: PromptCompletion,
    },
    PromptFailed {
        input: OwnerInput,
        remote: RemoteEffect,
        failure: ProviderWireFailure,
    },
    PromptCancelUnconfirmed {
        input: OwnerInput,
    },
    SteerStarted {
        input: OwnerInput,
        turn: TurnId,
    },
    SteerInvalidReply {
        input: OwnerInput,
    },
    SettingFinished {
        setting: OwnerSetting,
        remote: RemoteEffect,
        saved: bool,
    },
    SettingKept {
        setting: OwnerSetting,
    },
    ModelFastFinished {
        setting: OwnerSetting,
        fast: ModelFastOutcome,
    },
    SettingNotSent {
        setting: OwnerSetting,
        refusal: SessionOwnerRefusal,
    },
    InputUnsent {
        input: OwnerInput,
        reason: RevokeReason,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::session_owner) enum SessionOwnerEffect {
    ArmDeadline(SessionDeadline),
    Wire(SessionWireRequest),
    Store(SessionStoreRequest),
    Publish(SessionPublication),
    Reply(SessionOwnerReply),
    PrepareHost {
        restore_notices: Vec<String>,
        run: RunAttempt<LoadAttempt>,
        catalogue: Arc<ProviderSettingsCatalog>,
    },
    ForwardTool {
        generation: SessionGeneration,
        tool_id: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SettingEffectInProgress {
    SettingInFlight(Option<crate::session_setting_machine::SessionSetting>),
    PromptInProgress,
    FencedSetting(Option<crate::session_setting_machine::SessionSetting>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectInProgress {
    TurnInProgress,
    PromptDispatch,
    QueuedPrompts,
    SettingChange,
    Steer,
    Cancel,
    Create,
    ProviderDisconnected,
    CreateOnActiveOwner,
    SettingCancelTooLate,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionOwnerRefusal {
    Cell(state_machine_core::TransitionError<SessionCellRefusal>),
    GenerationChanged,
    SettingsUnresolved,
    SettingContextChanged,
    InputAlreadyAdmitted,
    EffectInProgress(EffectInProgress),
    SettingEffectInProgress(SettingEffectInProgress),
    CancelTargetInactive,
    QueueFull,
    QueueUnsupported,
    CannotSteer,
    NoActiveTurn,
    NamedSteerTurnChanged { actual: TurnId },
    SkillSelectionChanged,
}

impl SessionOwnerRefusal {
    #[must_use]
    pub const fn lifecycle_refusal(
        &self,
    ) -> Option<crate::session_lifecycle_machine::SessionLifecycleRefusal> {
        match self {
            Self::Cell(state_machine_core::TransitionError::Domain(
                SessionCellRefusal::Lifecycle(refusal),
            )) => Some(*refusal),
            _ => None,
        }
    }

    #[must_use]
    pub const fn retry_advice(&self) -> Option<&'static str> {
        match self {
            Self::GenerationChanged => {
                Some("the session was restored again; send again if still needed")
            }
            _ => None,
        }
    }
}
