//! What the owner publishes for readers outside its mailbox: the session snapshot, and the
//! ordered publication batches that carry its committed facts.

use super::super::{
    LastLiveTurn, OwnerInput, RunAttempt, SessionGeneration, SessionLifecycle, SessionPublication,
    SessionTurn,
};
use super::{
    ObservedSetting, OwnerAddress, OwnerIncarnation, PermissionModeReason, RecordingWait,
    RestoreResult, SettingEvidence,
};
use crate::session_lifecycle_machine::LoadAttempt;
use crate::session_setting_machine::{
    SessionSetting, SettingApplication, SettingValueId, UnresolvedCause,
};
use crate::{ProviderSettingKind, ProviderSettingsCatalog};
use session_event_model::{
    CapabilityReport, SessionEvent, SessionSettings, SessionState, SkillView, TypedItemFact,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct BatchId {
    pub incarnation: OwnerIncarnation,
    pub sequence: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoryAvailability {
    Available,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InFlightSettingSnapshot {
    pub application: SettingApplication,
    pub observed: SettingValueId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnresolvedSettingSnapshot {
    pub cause: UnresolvedCause,
    pub observed: SettingValueId,
}

impl UnresolvedSettingSnapshot {
    pub(in crate::session_owner) fn from_setting(setting: &SessionSetting) -> Option<Self> {
        let (cause, observed) = match setting {
            SessionSetting::Unresolved { cause, observed } => (*cause, observed),
            SessionSetting::Changing {
                prior_outcome_unknown: true,
                observed,
                ..
            } => (UnresolvedCause::OutcomeUnknown, observed),
            SessionSetting::Current { .. }
            | SessionSetting::Changing {
                prior_outcome_unknown: false,
                ..
            } => return None,
        };
        Some(Self {
            cause,
            observed: observed.clone(),
        })
    }
}

/// A turn the program runs or ran by itself, without a prompt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservedOwnTurn {
    Running(crate::session_turn_machine::TurnId),
    Ended(crate::session_turn_machine::TurnId),
}

impl ObservedOwnTurn {
    #[must_use]
    pub const fn turn(self) -> crate::session_turn_machine::TurnId {
        match self {
            Self::Running(turn) | Self::Ended(turn) => turn,
        }
    }

    #[must_use]
    pub const fn running_turn(self) -> Option<crate::session_turn_machine::TurnId> {
        match self {
            Self::Running(turn) => Some(turn),
            Self::Ended(_) => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSnapshot {
    pub settings_catalogue: Option<std::sync::Arc<crate::ProviderSettingsCatalog>>,
    pub owner: OwnerAddress,
    pub lifecycle: SessionLifecycle,
    pub turn: SessionTurn,
    pub unattributed_running: bool,
    pub foreground: Option<OwnerInput>,
    pub recent_steer: Option<OwnerInput>,
    pub settings: BTreeMap<ProviderSettingKind, SettingEvidence>,
    pub mode_reason: Option<PermissionModeReason>,
    pub unresolved_settings: BTreeMap<ProviderSettingKind, UnresolvedSettingSnapshot>,
    pub in_flight_settings: BTreeMap<ProviderSettingKind, InFlightSettingSnapshot>,
    /// Published with the hold so another failure cannot resurrect a resolved seed.
    pub applied_setting_seeds: std::collections::BTreeSet<uuid::Uuid>,
    pub keep_fast_off: bool,
    pub settings_block_input: bool,
    /// A setting change is under way, from its admission until its outcome is recorded:
    /// the owner refuses an idle-only prompt until it ends. Its end changes the snapshot
    /// even when nothing else does, since its confirmed value was published before.
    pub setting_in_progress: bool,
    pub history: HistoryAvailability,
    pub last_restore: Option<RestoreResult>,
    pub last_live_turn: Option<LastLiveTurn>,
    pub cancel_unconfirmed: Option<OwnerInput>,
    pub provider_started_turn: Option<OwnerInput>,
    /// The newest turn the program ran by itself. `turn` is idle meanwhile, because it holds
    /// up nothing; only what a reader sees is running.
    pub own_turn: Option<ObservedOwnTurn>,
    pub projection: SessionProjection,
    pub queue: Vec<QueueEntrySnapshot>,
}

impl SessionSnapshot {
    /// Why this prompt of the line waits for the session log: the first one waits for it, and
    /// the others wait for the first one.
    #[must_use]
    pub fn recording_wait_of(&self, operation: uuid::Uuid) -> Option<RecordingWait> {
        let mut line = self.queue.iter().filter(|entry| !entry.started);
        let first = line.clone().next()?;
        line.any(|entry| entry.input.operation == operation)
            .then_some(first.recording)
            .flatten()
    }

    /// Values the owner can currently confirm to a settings or capabilities reader.
    #[must_use]
    pub fn effective_settings(&self) -> crate::EffectiveProviderSettings {
        self.reported_settings(false)
    }

    /// The same run may finish closing between a successful change and its
    /// caller waking. Its final snapshot demotes every value to LastConfirmed.
    #[must_use]
    pub fn last_known_settings(&self) -> crate::EffectiveProviderSettings {
        self.reported_settings(true)
    }

    fn reported_settings(&self, include_last: bool) -> crate::EffectiveProviderSettings {
        use crate::{ProviderSettingKind, session_owner::ObservedSetting};
        let current = |kind| {
            self.settings
                .get(&kind)
                .and_then(|evidence| match &evidence.value {
                    ObservedSetting::Confirmed(value) => Some(value.0.clone()),
                    ObservedSetting::LastConfirmed(value) if include_last => Some(value.0.clone()),
                    _ => None,
                })
        };
        crate::EffectiveProviderSettings {
            mode: current(ProviderSettingKind::Mode),
            model: current(ProviderSettingKind::Model),
            effort: current(ProviderSettingKind::Effort),
            fast: current(ProviderSettingKind::Fast).map(|value| {
                if crate::provider_settings_catalog::is_fast_off_select_value(&value) {
                    crate::FastObserved::Off
                } else {
                    crate::FastObserved::On
                }
            }),
        }
    }

    #[must_use]
    pub fn activity(&self) -> crate::ProviderSessionActivity {
        use crate::ProviderSessionActivity;
        match self.lifecycle {
            SessionLifecycle::Live { .. }
                if self.turn == SessionTurn::Idle && !self.unattributed_running =>
            {
                ProviderSessionActivity::Idle
            }
            SessionLifecycle::Live { .. } => ProviderSessionActivity::Running,
            SessionLifecycle::Loading { .. }
            | SessionLifecycle::Closing { .. }
            | SessionLifecycle::NotLoaded { .. } => ProviderSessionActivity::NotLoaded,
        }
    }

    /// The exact observed ending in the currently live, idle run.
    #[must_use]
    pub fn live_idle_ended_turn(&self) -> Option<&LastLiveTurn> {
        let SessionLifecycle::Live { generation } = self.lifecycle else {
            return None;
        };
        let ended = self.last_live_turn.as_ref()?;
        (self.turn == SessionTurn::Idle
            && self.foreground.is_none()
            && ended.generation == generation
            && matches!(
                ended.outcome,
                session_event_model::TurnOutcome::Ended { .. }
            ))
        .then_some(ended)
    }

    /// The model this owner confirms (or last confirmed): the model the session runs.
    #[must_use]
    pub fn confirmed_model(&self) -> Option<&SettingValueId> {
        confirmed_model(&self.settings)
    }
}

/// The model these owner settings confirm, or last confirmed.
#[must_use]
pub fn confirmed_model(
    settings: &BTreeMap<ProviderSettingKind, SettingEvidence>,
) -> Option<&SettingValueId> {
    settings
        .get(&ProviderSettingKind::Model)
        .and_then(|evidence| match &evidence.value {
            ObservedSetting::Confirmed(value) | ObservedSetting::LastConfirmed(value) => {
                Some(value)
            }
            ObservedSetting::Unknown => None,
        })
}

/// The model a submission was authorized for. The owner admits it only while
/// it still confirms that model, checked when the owner takes the submission
/// from its mailbox.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ModelAuthorization {
    /// Decided without regard to the model (warming on a local cadence).
    AnyModel,
    /// Authorized for this model (`None`: no model was known).
    Authorized(Option<SettingValueId>),
}

impl ModelAuthorization {
    /// Whether an owner confirming `confirmed` may admit the submission.
    #[must_use]
    pub fn admits(&self, confirmed: Option<&SettingValueId>) -> bool {
        match self {
            Self::AnyModel => true,
            Self::Authorized(authorized) => authorized.as_ref() == confirmed,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionProjection {
    pub state: SessionState,
    pub capabilities: Option<CapabilityReport>,
    pub settings: Option<SessionSettings>,
    pub skills: SkillView,
    pub offered_commands: Vec<session_event_model::OfferedCommand>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueEntrySnapshot {
    pub sequence: u64,
    pub input: OwnerInput,
    pub started: bool,
    /// It waits because the session log is behind.
    pub recording: Option<RecordingWait>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PublicationBatch {
    Commit {
        id: BatchId,
        facts: Vec<PublicationFact>,
    },
    Rebase {
        id: BatchId,
        baseline: Box<SessionSnapshot>,
        history: HistoryAvailability,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PublicationFact {
    ReplayBoundary(RunAttempt<LoadAttempt>),
    PartialReplayBoundary(RunAttempt<LoadAttempt>),
    HistoryUnavailable(RunAttempt<LoadAttempt>),
    Replay {
        run: RunAttempt<LoadAttempt>,
        event: SessionEvent,
    },
    ReplayItem {
        run: RunAttempt<LoadAttempt>,
        fact: TypedItemFact,
    },
    Capabilities {
        run: SessionGeneration,
        report: CapabilityReport,
    },
    Settings {
        run: SessionGeneration,
        settings: SessionSettings,
        observed: BTreeMap<ProviderSettingKind, SettingEvidence>,
        accepted: Option<AcceptedRunSettings>,
    },
    Live(SessionPublication),
    Stream {
        run: SessionGeneration,
        event: SessionEvent,
    },
    StreamItem {
        run: SessionGeneration,
        fact: TypedItemFact,
    },
    Skills {
        run: SessionGeneration,
        view: SkillView,
    },
}

pub type AcceptedRunSettings =
    switchboard_harness_contracts::AcceptedRunSettings<ProviderSettingsCatalog>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PublicationResult {
    Applied(BatchId),
    Refused(BatchId),
}
