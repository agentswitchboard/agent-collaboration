//! Harness observations and refusal guidance for lifecycle calls.

use std::sync::Arc;

use crate::harness_identity::HarnessSessionId;
use crate::{
    CloseAttempt, EventPort, LoadAttempt, ModelReasoningMetadata, OwnerAddress,
    ProviderConfigOption, ProviderSettingsCatalogRecord, ReservedReply, RunAttempt,
    SessionGeneration, TurnId, WriterState,
};

pub type LifecycleReply<Fact> = Box<dyn ReservedReply<Fact>>;

/// The receiver binds this port to an exact opening attempt or activated run.
pub type LifecycleEventPort<Event, SkillView, TurnOutcome, ItemFact> =
    Arc<dyn EventPort<LifecycleFact<Event, SkillView, TurnOutcome, ItemFact>>>;

/// One observation of a session: a chronological event or a typed item change. A
/// sequence of them keeps the order the harness made them in, because the events around
/// an item (the turn started and ended) say which turn the item belongs to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionObservation<Event, ItemFact> {
    Event(Event),
    Item(ItemFact),
}

/// Activity observed for the run without attributing a turn or crediting an input.
/// Idle commits independently of queued dispatch. Silence has no idle timeout:
/// close, run loss or connection loss clears running activity without an Idle report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservedRunActivity {
    Running,
    Idle,
}

pub enum LifecycleFact<Event, SkillView, TurnOutcome, ItemFact> {
    /// Captured load history in ingress order: events and typed item changes interleaved
    /// as the harness made them. The opening answer reports capture completeness. Empty
    /// history is valid, and unavailable replay fails the open.
    Replay {
        run: RunAttempt<LoadAttempt>,
        history: Vec<SessionObservation<Event, ItemFact>>,
    },
    /// What the live stream observed for one harness update, in order: its events and
    /// typed item changes, admitted against the run and turn once and published together.
    StreamFlush {
        run: SessionGeneration,
        turn: StreamTurn,
        observations: Vec<SessionObservation<Event, ItemFact>>,
    },
    ConversationReset {
        run: SessionGeneration,
        new_provider_session_id: HarnessSessionId,
    },
    CatalogueObserved {
        run: SessionGeneration,
        update: ProviderSettingsUpdate,
    },
    SkillView {
        run: SessionGeneration,
        view: SkillView,
    },
    ObservedActivity {
        run: SessionGeneration,
        activity: ObservedRunActivity,
    },
    /// The program works by itself: nobody sent a prompt, and no turn runs.
    OwnTurnObserved {
        run: SessionGeneration,
        turn: TurnId,
    },
    ObservedTurnEnded {
        run: SessionGeneration,
        turn: TurnId,
        outcome: TurnOutcome,
    },
    OutputLimit {
        run: SessionGeneration,
        turn: TurnId,
    },
    /// This reader can no longer observe its run. The harness may still be alive.
    RunObservationFailed { run: SessionGeneration },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StreamTurn {
    /// The reader or callback captured the turn, or observed that there was none.
    Observed(Option<TurnId>),
    /// The producer knows the generation. The receiving controller looks up its current turn.
    AtIngress,
}

/// A decoded catalogue delta. An omitted reasoning update keeps the prior reasoning metadata.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderSettingsUpdate {
    /// An agent notification numbered before its SDK reader and the reply task separate.
    Ordered {
        frame: u64,
        update: Box<ProviderSettingsUpdate>,
    },
    CurrentMode(String),
    ConfigOptions {
        options: Vec<ProviderConfigOption>,
        model_reasoning: Option<ModelReasoningMetadata>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatalogueRequest {
    Harness,
    Session {
        owner: OwnerAddress,
        run: SessionGeneration,
    },
}

pub enum CatalogueFact {
    Reported(Arc<ProviderSettingsCatalogRecord>),
    Unavailable(LifecycleRefusal),
}

/// A close observation never substitutes for local release of the connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseFact {
    Closed {
        run: RunAttempt<CloseAttempt>,
    },
    RefusedStillLive {
        run: RunAttempt<CloseAttempt>,
    },
    NotOffered {
        run: RunAttempt<CloseAttempt>,
    },
    Unknown {
        run: RunAttempt<CloseAttempt>,
        cause: CloseUncertainty,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseUncertainty {
    ReplyLost,
    InvalidReply,
    EffectUnconfirmed,
}

impl CloseFact {
    #[must_use]
    pub const fn valid_moves(self) -> &'static [LifecycleMove] {
        match self {
            Self::Closed { .. } | Self::NotOffered { .. } => &[LifecycleMove::Retire],
            Self::RefusedStillLive { .. } => &[LifecycleMove::AdmitAgain, LifecycleMove::Retire],
            Self::Unknown { .. } => &[LifecycleMove::KeepOutcomeUnknown],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LifecycleMove {
    CorrectRequest,
    WaitForWriter,
    WaitForOpening,
    /// Continue the exact held opening using its existing setup path.
    ContinueHeldOpening,
    /// Load the session already bound to this owner.
    LoadBoundSession,
    /// Activate the exact configured or prepared opening.
    ActivateOpening,
    /// Close the exact currently active run.
    CloseActiveRun,
    /// Start a new opening attempt through the owner binding.
    Reopen,
    CreateFromSavedSetup,
    WaitForClose,
    UseSavedCatalogue,
    ReportUnavailable,
    /// The owner cannot keep executing with this binding or completion path.
    StopOwner,
    KeepOutcomeUnknown,
    KeepActiveRun,
    AdmitAgain,
    Retire,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeldOpeningKind {
    Create,
    Restore,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActivationRefusal {
    ConnectionRetired,
    WriterStopped,
    AttemptMismatch,
    OpeningNotHeld,
    OpeningInProgress,
    OpeningAlreadyHeld(HeldOpeningKind),
    OperationNotOffered,
    AlreadyActive,
    RouteUnavailable,
    ReaderUnavailable,
    OpeningState(LifecycleRefusal),
}

impl ActivationRefusal {
    #[must_use]
    pub const fn valid_moves(self) -> &'static [LifecycleMove] {
        match self {
            Self::ConnectionRetired | Self::WriterStopped => &[LifecycleMove::StopOwner],
            Self::AttemptMismatch => &[LifecycleMove::CorrectRequest],
            Self::OpeningNotHeld => &[LifecycleMove::Reopen],
            Self::OpeningInProgress => &[LifecycleMove::WaitForOpening],
            Self::OpeningAlreadyHeld(_) => &[LifecycleMove::ContinueHeldOpening],
            Self::OperationNotOffered | Self::RouteUnavailable | Self::ReaderUnavailable => {
                &[LifecycleMove::ReportUnavailable]
            }
            Self::AlreadyActive => &[LifecycleMove::KeepActiveRun, LifecycleMove::Retire],
            Self::OpeningState(reason) => reason.valid_moves(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LifecycleRefusal {
    Encoding,
    Writer(WriterState),
    ConnectionRetired,
    RouteUnavailable,
    BoundRouteUnavailable,
    RouteClosing,
    AttemptMismatch,
    /// An existing opening still owns this attempt.
    OpeningInProgress,
    OpeningAlreadyHeld(HeldOpeningKind),
    OpeningNotHeld,
    BoundSessionNotLoaded,
    OpeningPrepared,
    OpeningActive,
    CloseAlreadyRefused,
    OpeningEnded,
    SettingValueNotOffered,
    SettingSetterUnavailable,
    CatalogueUnavailable,
    InvalidCatalogueReply,
    OperationNotOffered,
}

impl LifecycleRefusal {
    #[must_use]
    pub const fn valid_moves(self) -> &'static [LifecycleMove] {
        match self {
            Self::Encoding | Self::AttemptMismatch | Self::SettingValueNotOffered => {
                &[LifecycleMove::CorrectRequest]
            }
            Self::Writer(WriterState::Full) => &[LifecycleMove::WaitForWriter],
            Self::Writer(WriterState::Stopped) | Self::ConnectionRetired => {
                &[LifecycleMove::StopOwner]
            }
            Self::OpeningInProgress => &[LifecycleMove::WaitForOpening],
            Self::OpeningAlreadyHeld(_) => &[LifecycleMove::ContinueHeldOpening],
            Self::BoundSessionNotLoaded => &[LifecycleMove::LoadBoundSession],
            Self::OpeningPrepared => &[LifecycleMove::ActivateOpening],
            Self::OpeningActive => &[
                LifecycleMove::KeepActiveRun,
                LifecycleMove::CloseActiveRun,
                LifecycleMove::Retire,
            ],
            Self::CloseAlreadyRefused => &[LifecycleMove::AdmitAgain, LifecycleMove::Retire],
            Self::OpeningEnded => &[],
            Self::BoundRouteUnavailable => &[LifecycleMove::Retire],
            Self::RouteUnavailable | Self::OpeningNotHeld => &[LifecycleMove::Reopen],
            Self::RouteClosing => &[LifecycleMove::WaitForClose],
            Self::CatalogueUnavailable | Self::InvalidCatalogueReply => &[
                LifecycleMove::UseSavedCatalogue,
                LifecycleMove::ReportUnavailable,
            ],
            Self::OperationNotOffered | Self::SettingSetterUnavailable => {
                &[LifecycleMove::ReportUnavailable]
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestoreSettingRefusal {
    Harness(LifecycleRefusal),
    ReplyReservation,
}

impl RestoreSettingRefusal {
    #[must_use]
    pub const fn valid_moves(self) -> &'static [LifecycleMove] {
        match self {
            Self::Harness(refusal) => refusal.valid_moves(),
            Self::ReplyReservation => &[LifecycleMove::StopOwner],
        }
    }
}
