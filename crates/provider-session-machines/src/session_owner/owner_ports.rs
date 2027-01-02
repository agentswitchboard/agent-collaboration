use super::{
    InputId, OwnerInput, OwnerSetting, RunAttempt, SessionGeneration, SessionOwnerCommand,
    SessionOwnerReply, SessionStoreRequest, SessionStoreResult, SessionWireRequest,
    SessionWireResult, SteerOrigin, TurnId,
};
use crate::provider_settings_catalog::ProviderSettingsUpdate;
use crate::session_lifecycle_machine::{CloseAttempt, LoadAttempt};
use crate::session_setting_machine::SettingValueId;
use crate::{ProviderSettingKind, ProviderSettingsCatalog};
use session_event_model::{
    CapabilityReport, ProviderOffers, SessionEvent, SessionItem, SessionSettings, TypedItemFact,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

#[path = "owner_pending_ports.rs"]
mod owner_pending_ports;
#[path = "owner_snapshot.rs"]
mod owner_snapshot;
pub(in crate::session_owner) use owner_pending_ports::*;
pub use owner_snapshot::*;

pub use switchboard_harness_contracts::{
    ActivationRefusal, CancelDrainReport, ConnectionEpoch, DispatchResult, FastFollowUp,
    InitialSettingFailure, InitialSettingObservation, ObservedRunActivity, OwnerAddress,
    OwnerIncarnation, ProviderWireFailure, ProviderWireFailureKind, SettingReadback,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerMailboxEvent {
    pub owner: OwnerAddress,
    pub event: OwnerEvent,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OwnerEvent {
    ConversationReset {
        run: SessionGeneration,
        new_provider_session_id: switchboard_harness_contracts::HarnessSessionId,
    },
    Command(SessionOwnerCommand),
    DeliveryEvidence {
        placement: DeliveryPlacement,
        outcome: super::EffectOutcome,
    },
    ConnectionAttached,
    ConnectionLost,
    RunLost(SessionGeneration),
    /// Central has permanently ended the session for this local run.
    SessionSettled(SessionGeneration),
    Create(CreateProgress),
    Wire(SessionWireResult),
    Dispatch(DispatchResult),
    PromptRecordingBlocked {
        authorization: DispatchAuthorization,
        reason: RecordingWait,
    },
    Store(SessionStoreResult),
    Prepare(RestorePreparation),
    Publication(PublicationResult),
    Deadline(OwnerDeadline),
    RoutedTool(RoutedTool),
    Stream {
        run: SessionGeneration,
        expected_turn: Option<TurnId>,
        event: SessionEvent,
    },
    /// A typed item change a harness callback reported, admitted like `Stream`.
    StreamItem {
        run: SessionGeneration,
        expected_turn: Option<TurnId>,
        fact: TypedItemFact,
    },
    /// What a stream reader observed for one harness update, in order: admitted against
    /// the run and turn once and published as one batch. Each event keeps its own rule.
    StreamFlush {
        run: SessionGeneration,
        expected_turn: Option<TurnId>,
        observations: Vec<SessionObservation>,
    },
    CatalogueObserved {
        run: SessionGeneration,
        update: ProviderSettingsUpdate,
    },
    SubmittedInput {
        input: OwnerInput,
        item: session_event_model::SessionItem,
    },
    Replay {
        run: RunAttempt<LoadAttempt>,
        history: Vec<SessionObservation>,
    },
    SkillView {
        run: SessionGeneration,
        view: ProviderOffers,
    },
    ObservedActivity {
        run: SessionGeneration,
        activity: ObservedRunActivity,
    },
    OwnTurnObserved {
        run: SessionGeneration,
        turn: TurnId,
    },
    ObservedTurnEnded {
        run: SessionGeneration,
        turn: TurnId,
        outcome: session_event_model::TurnOutcome,
    },
    OutputLimit {
        run: SessionGeneration,
        turn: TurnId,
    },
}

pub use switchboard_harness_contracts::{AuthorizationTarget, DispatchAuthorization};

/// An event or a typed item change, as the owner holds a load's history until activation
/// and receives a stream reader's flush: in the order the harness made them.
pub type SessionObservation =
    switchboard_harness_contracts::SessionObservation<SessionEvent, TypedItemFact>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AuthorizedWork {
    Prompt(OwnerInput),
    Steer {
        input: OwnerInput,
        origin: SteerOrigin,
    },
    Cancel(OwnerInput),
    Setting {
        input_id: InputId,
        setting: OwnerSetting,
        value: SettingValueId,
    },
}

/// Why recording prevented this prompt from starting, captured at dispatch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PromptRecordingHold {
    StartupRecovery,
    OverdueRecords,
    FileBusy,
    SaveStalled,
    StorageFull,
    FileDamaged,
    FileUnavailable,
}

/// Why and since when the session log is behind. A prompt that waits in the line keeps its place
/// for as long; a new one on an idle session is refused with this.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordingWait {
    pub hold: PromptRecordingHold,
    /// Since when, and for how long when this was read. Unknown while the log still recovers at
    /// the Router's start.
    pub since_ms: Option<i64>,
    pub behind_for: Option<std::time::Duration>,
}

impl RecordingWait {
    fn behind_for(self) -> String {
        self.behind_for.map_or_else(String::new, |time| {
            format!(", for {} s now", time.as_secs().max(1))
        })
    }

    /// What a prompt in the line waits for.
    #[must_use]
    pub fn waiting_reason(self) -> String {
        format!(
            "{RECORDING_BEHIND} because {}. The prompt keeps its place and is sent when saving has caught up.",
            self.hold.cause()
        )
    }

    /// No later save can be expected: whoever waits is told at once.
    #[must_use]
    pub const fn needs_a_person(self) -> bool {
        matches!(
            self.hold,
            PromptRecordingHold::FileDamaged | PromptRecordingHold::FileUnavailable
        )
    }
}

const RECORDING_BEHIND: &str = "The Router cannot save session records right now";

impl PromptRecordingHold {
    const fn cause(self) -> &'static str {
        match self {
            Self::StartupRecovery => "the session log is still recovering",
            Self::OverdueRecords => "earlier records are still waiting to be saved",
            Self::FileBusy => "the session log file is busy",
            Self::SaveStalled => "a save is taking too long",
            Self::StorageFull => "the disk or session log is full",
            Self::FileDamaged => "the session log file is damaged",
            Self::FileUnavailable => "the session log file is unavailable",
        }
    }
}

#[path = "lifecycle/dispatch_refusal.rs"]
mod dispatch_refusal;
pub use dispatch_refusal::*;

pub use switchboard_harness_contracts::PendingTurnResponse;

pub use switchboard_harness_contracts::TurnMembership;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RoutedTool {
    Exact {
        run: SessionGeneration,
        turn: TurnId,
        tool_id: String,
    },
    Replay {
        run: RunAttempt<LoadAttempt>,
        item: SessionItem,
    },
    Observed {
        run: SessionGeneration,
        turn: Option<TurnId>,
        tool_id: String,
        observation: super::ToolObservation,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CreateProgress {
    AwaitingRegistration {
        operation: Uuid,
    },
    ProviderId {
        operation: Uuid,
        provider_id: String,
    },
    Configured {
        operation: Uuid,
        facts: Box<CreatedSessionFacts>,
    },
    Activated {
        operation: Uuid,
        facts: Box<CreatedSessionFacts>,
    },
    AlreadyOwned {
        operation: Uuid,
    },
    Failed {
        operation: Uuid,
        remote: super::RemoteEffect,
    },
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CreatedSessionFacts {
    pub capabilities: CapabilityReport,
    pub settings: SessionSettings,
    pub catalogue: Arc<ProviderSettingsCatalog>,
    pub router_auto_requested: bool,
    pub mode_reason: Option<PermissionModeReason>,
    pub keep_fast_off: bool,
    pub failed_setting: Option<InitialSettingFailure>,
}

pub use switchboard_harness_contracts::PermissionModeReason;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelFastOutcome {
    ConfirmedOff,
    NotOffered,
    Refused,
    Unconfirmed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RestorePreparation {
    RouteReady(RunAttempt<LoadAttempt>),
    Activation {
        run: RunAttempt<LoadAttempt>,
        result: Result<(), ActivationRefusal>,
    },
    HostReady {
        run: RunAttempt<LoadAttempt>,
        capabilities: CapabilityReport,
        settings: SessionSettings,
        observed: BTreeMap<ProviderSettingKind, SettingEvidence>,
    },
    FastOff {
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        observation: SettingEvidence,
        catalogue: Option<Arc<ProviderSettingsCatalog>>,
    },
    Failed {
        run: RunAttempt<LoadAttempt>,
        stage: PreparationStage,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreparationStage {
    SavedSetup,
    Route,
    HostSetup,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestorePhase {
    Preflight,
    Attempted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RestoreFailure {
    Lost {
        reported: Option<ProviderWireFailure>,
    },
    Refused(ProviderWireFailure),
    ProviderError(ProviderWireFailure),
    NotEnqueued,
    Disconnected,
    OutcomeUnknown,
    NoAnswer,
    LocalPrerequisite {
        stage: PreparationStage,
    },
    Closed,
}

impl RestoreFailure {
    #[must_use]
    pub const fn from_coded(failure: ProviderWireFailure) -> Self {
        match failure.kind {
            ProviderWireFailureKind::SessionNotFound
            | ProviderWireFailureKind::ResourceNotFound => Self::Lost {
                reported: Some(failure),
            },
            ProviderWireFailureKind::RestoreFailed
            | ProviderWireFailureKind::Rejected
            | ProviderWireFailureKind::RequestCancelled => Self::ProviderError(failure),
            _ => Self::Refused(failure),
        }
    }

    #[must_use]
    pub const fn coded_evidence(&self) -> Option<ProviderWireFailure> {
        match self {
            Self::Lost { reported } => *reported,
            Self::Refused(evidence) | Self::ProviderError(evidence) => Some(*evidence),
            _ => None,
        }
    }

    #[must_use]
    pub const fn next_step(&self) -> &'static str {
        match self {
            Self::Lost { .. } => {
                "the provider no longer knows this session, so start a new session with the same setup"
            }
            Self::ProviderError(_) => {
                "the provider failed while restoring this session, so retry it"
            }
            Self::Refused(_) => {
                "the provider refused to restore this session, so check the provider before retrying"
            }
            Self::NotEnqueued => "the Router couldn't send the restore, so retry this session",
            Self::Disconnected => {
                "the provider disconnected before confirming the restore, so reconnect and retry this session"
            }
            Self::OutcomeUnknown => "the provider did not confirm whether it restored the session",
            Self::NoAnswer => {
                "the provider did not answer the restore in time, so retry this session"
            }
            Self::LocalPrerequisite { .. } => {
                "retry the restore when the Router can prepare the session"
            }
            Self::Closed => "the session was closed; reopen it if it is still needed",
        }
    }
}

pub use switchboard_harness_contracts::{ObservationCause, ObservedSetting, SettingEvidence};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RestoreDisposition {
    Restored {
        earlier_unanswered: bool,
    },
    Retired {
        failure: RestoreFailure,
        remote: super::RemoteEffect,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RestoreResult {
    pub attempt: RunAttempt<LoadAttempt>,
    pub phase: RestorePhase,
    pub disposition: RestoreDisposition,
    pub observed: BTreeMap<ProviderSettingKind, SettingEvidence>,
    /// Capture evidence for a successfully activated load. Resume makes no replay claim.
    pub replay: Option<switchboard_harness_contracts::ReplayCompleteness>,
}

impl RestoreResult {
    #[must_use]
    pub const fn replay_warning(
        &self,
        via: crate::session_lifecycle_machine::RestoreVia,
    ) -> Option<&'static str> {
        if matches!(
            (via, &self.disposition),
            (
                crate::session_lifecycle_machine::RestoreVia::Load,
                RestoreDisposition::Restored {
                    earlier_unanswered: true
                }
            )
        ) {
            Some("an earlier load timed out; replayed history may include its late events")
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OwnerDeadline {
    DeliveryEvidence(DeliveryPlacement),
    ReadSetup(RunAttempt<LoadAttempt>),
    RestoreWire(RunAttempt<LoadAttempt>),
    RestoreModel(RunAttempt<LoadAttempt>),
    RestoreEffort(RunAttempt<LoadAttempt>),
    RestoreMode(RunAttempt<LoadAttempt>),
    RestoreFastOff(RunAttempt<LoadAttempt>),
    HostPrepare(RunAttempt<LoadAttempt>),
    DispatchMark { input: OwnerInput },
    UndoStore { input: OwnerInput },
    Close(RunAttempt<CloseAttempt>),
    SettingWire(OwnerSetting),
    SettingStore(OwnerSetting),
    TerminalStore(TerminalWriteId),
    Enqueue(DispatchAuthorization),
    CancelDrain(DispatchAuthorization),
    CancelConfirmation(DispatchAuthorization),
    SteerResult(DispatchAuthorization),
    Rebase(BatchId),
    Create(Uuid),
    CreateSetup(Uuid),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteRetirement {
    RestoreFailed,
    Closed,
    ConnectionLost,
    RunLost,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OwnerEffect {
    RecordProviderSessionReset {
        run: SessionGeneration,
        new_provider_session_id: switchboard_harness_contracts::HarnessSessionId,
    },
    RecordDeliveryEvidence(DeliveryPlacement),
    Arm {
        deadline: OwnerDeadline,
        budget: Duration,
    },
    Wire(SessionWireRequest),
    Authorize {
        authorization: DispatchAuthorization,
        work: AuthorizedWork,
    },
    DrainCancel(DispatchAuthorization),
    TakeCancel {
        authorization: DispatchAuthorization,
        expired: bool,
    },
    CancelSent {
        authorization: DispatchAuthorization,
        operation: Uuid,
        drain: CancelDrainReport,
    },
    /// The executor synchronously arbitrates with take and reports the
    /// result before processing the next mailbox event. It never awaits I/O.
    Revoke {
        authorization: DispatchAuthorization,
        reason: RevokeReason,
    },
    CallbackMembership(TurnMembership),
    Store(SessionStoreRequest),
    PrepareHost {
        restore_notices: Vec<String>,
        run: RunAttempt<LoadAttempt>,
        catalogue: Arc<ProviderSettingsCatalog>,
    },
    PrepareRoute(RunAttempt<LoadAttempt>),
    ActivateRestored {
        run: RunAttempt<LoadAttempt>,
        accepted: AcceptedRunSettings,
    },
    ActivateCreated {
        operation: Uuid,
        generation: SessionGeneration,
        facts: Box<CreatedSessionFacts>,
    },
    Publish(PublicationBatch),
    Reply(SessionOwnerReply),
    ReplyUnsaved(SessionOwnerReply),
    RestoreSettled {
        operation: Uuid,
        result: RestoreResult,
    },
    AdoptProviderId {
        operation: Uuid,
        provider_id: String,
    },
    CreateSettled {
        operation: Uuid,
        outcome: CreateOutcome,
    },
    RetireRoute(SessionGeneration, RouteRetirement),
    ReopenRoute(RunAttempt<CloseAttempt>),
    CancelNotSent {
        authorization: DispatchAuthorization,
        operation: Uuid,
        reason: RevokeReason,
    },
    InputQueued(OwnerInput),
    SettingQueued {
        input: InputId,
        setting: OwnerSetting,
    },
    PromptTaken(OwnerInput),
    SteerSubmitted(OwnerInput),
    ProviderStartedTurn(OwnerInput),
    ForwardTool {
        run: SessionGeneration,
        turn: Option<TurnId>,
        tool_id: String,
    },
}

/// Placement stamped before Host evidence or any durable dispatch mark.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeliveryPlacement {
    pub owner: OwnerAddress,
    pub input: OwnerInput,
    pub kind: DeliveryPlacementKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeliveryPlacementKind {
    Start,
    Steer,
    Queue,
}

/// The mailbox validates this incarnation and epoch before applying any result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerOutbox {
    pub owner: OwnerAddress,
    pub effects: Vec<OwnerEffect>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreateOutcome {
    Adopted(SessionGeneration),
    SessionIdInUse,
    Failed(super::RemoteEffect),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CloseRequest {
    pub run: RunAttempt<CloseAttempt>,
    pub provider_supports_close: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct TerminalWriteId {
    pub incarnation: OwnerIncarnation,
    pub sequence: u64,
}
