//! Reasons a submitted input cannot proceed and what the caller sees.
use super::TurnId;
use uuid::Uuid;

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

/// The live operation that keeps an input from being sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DispatchHolder {
    /// An earlier input. Once it has gone the way is free.
    Send { operation: Uuid },
    /// A close of the session. Waiting for it does not help.
    Close,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RevokeReason {
    EarlierOutcomeUnknown {
        operation: Uuid,
    },
    EarlierSendInFlight {
        operation: Uuid,
    },
    /// A close is under way, and not saved yet.
    BeingClosed,
    RestoreDidNotActivate,
    NotLoaded,
    QueueCancelled,
    QueueClosed,
    QueueConnectionLost,
    DeliveryEvidenceUnavailable,
    SkillSelectionChanged,
    SettingsUnresolved,
    RunReplaced,
    NamedSteerRunReplaced,
    Cancelled,
    Closed,
    EnqueueExpired,
    RecordingBehind(RecordingWait),
    ConnectionLost,
    TurnEnded,
    NamedSteerTurnChanged {
        actual: TurnId,
    },
    NoActiveTurn,
    ProviderSteerRefused,
    ProviderSteerNeedsPrompt,
    /// The agent took nothing in, because it waits for the answer to one of its asks. The
    /// same input can be taken once that has its answer.
    ProviderWaitsForAnswer,
}

impl RevokeReason {
    #[must_use]
    pub const fn queue_not_sent_reason(self) -> Option<crate::queued_entry_machine::NotSentReason> {
        use crate::queued_entry_machine::NotSentReason;
        match self {
            Self::QueueCancelled => Some(NotSentReason::CancelledFromQueue),
            Self::QueueClosed => Some(NotSentReason::SessionClosed),
            Self::QueueConnectionLost => Some(NotSentReason::ProviderConnectionClosed),
            Self::EarlierOutcomeUnknown { .. }
            | Self::EarlierSendInFlight { .. }
            | Self::BeingClosed
            | Self::RestoreDidNotActivate
            | Self::NotLoaded
            | Self::DeliveryEvidenceUnavailable
            | Self::SkillSelectionChanged
            | Self::SettingsUnresolved
            | Self::RunReplaced
            | Self::NamedSteerRunReplaced
            | Self::Cancelled
            | Self::Closed
            | Self::EnqueueExpired
            | Self::RecordingBehind(_)
            | Self::ConnectionLost
            | Self::TurnEnded
            | Self::NamedSteerTurnChanged { .. }
            | Self::NoActiveTurn
            | Self::ProviderSteerRefused
            | Self::ProviderSteerNeedsPrompt
            | Self::ProviderWaitsForAnswer => None,
        }
    }

    #[must_use]
    pub const fn human_phrase(self) -> &'static str {
        match self {
            Self::EarlierOutcomeUnknown { .. } => "not sent: an earlier outcome is unknown",
            Self::EarlierSendInFlight { .. } => EARLIER_SEND_IN_FLIGHT,
            Self::BeingClosed => BEING_CLOSED,
            Self::RestoreDidNotActivate => {
                "the session could not be loaded; send it again to try once more"
            }
            Self::NotLoaded => "session is not loaded; send a prompt to load it",
            Self::QueueCancelled => "not sent: cancelled from the queue",
            Self::QueueClosed => "not sent: session closed",
            Self::QueueConnectionLost => "not sent: provider connection closed",
            Self::DeliveryEvidenceUnavailable => {
                "the Router couldn't record delivery evidence; send again"
            }
            Self::SkillSelectionChanged => "invalid or stale skill selection",
            Self::SettingsUnresolved => {
                "settings-uncertain: run conversation settings set to resolve the unknown provider setting outcome"
            }
            Self::RunReplaced | Self::NamedSteerRunReplaced => {
                "the session was restored again; send again if still needed"
            }
            Self::Cancelled => "cancelled before sending",
            Self::Closed => "the session closed first; send again",
            Self::EnqueueExpired => "the Router couldn't send in time; send again",
            Self::RecordingBehind(_) => RECORDING_BEHIND,
            Self::ConnectionLost => "the provider connection ended; reconnect and send again",
            Self::TurnEnded | Self::NamedSteerTurnChanged { .. } => {
                "the turn you steered had already ended; send again"
            }
            Self::NoActiveTurn => "no running turn; send a prompt, or use auto",
            Self::ProviderSteerRefused => "steerFailed",
            Self::ProviderSteerNeedsPrompt => "the provider requires a new prompt",
            Self::ProviderWaitsForAnswer => {
                "the agent is waiting for an answer to its own question or approval request; send again once it has one"
            }
        }
    }

    #[must_use]
    pub fn display_detail(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::EarlierOutcomeUnknown { operation } => {
                earlier_outcome_unknown_answer(operation).into()
            }
            Self::EarlierSendInFlight { operation } => {
                earlier_send_in_flight_answer(operation).into()
            }
            Self::RecordingBehind(wait) => format!(
                "{RECORDING_BEHIND} because {}{}. Send the prompt again when saving has caught up.",
                wait.hold.cause(),
                wait.behind_for()
            )
            .into(),
            Self::BeingClosed
            | Self::RestoreDidNotActivate
            | Self::NotLoaded
            | Self::QueueCancelled
            | Self::QueueClosed
            | Self::QueueConnectionLost
            | Self::DeliveryEvidenceUnavailable
            | Self::SkillSelectionChanged
            | Self::SettingsUnresolved
            | Self::RunReplaced
            | Self::NamedSteerRunReplaced
            | Self::Cancelled
            | Self::Closed
            | Self::EnqueueExpired
            | Self::ConnectionLost
            | Self::TurnEnded
            | Self::NamedSteerTurnChanged { .. }
            | Self::NoActiveTurn
            | Self::ProviderSteerRefused
            | Self::ProviderSteerNeedsPrompt
            | Self::ProviderWaitsForAnswer => self.human_phrase().into(),
        }
    }
}

/// Shared by admission and dispatch when a close of the session is under way.
pub const BEING_CLOSED: &str = "not sent: the session is being closed";

const EARLIER_SEND_IN_FLIGHT: &str = "an earlier send is still in flight";

/// Shared by admission and dispatch when nobody there knows what the earlier work was. Only
/// its record says what can settle it.
pub fn earlier_outcome_unknown_answer(operation: impl std::fmt::Display) -> String {
    format!(
        "an earlier operation's outcome is unknown; `agent-collaboration conversation operation show --operation-id {operation}` says what it was; if it was a prompt, check the session, then run operation reconcile for {operation}"
    )
}

/// Shared by admission and dispatch when an earlier operation holds the way.
pub fn earlier_send_in_flight_answer(operations: impl std::fmt::Display) -> String {
    format!("{EARLIER_SEND_IN_FLIGHT}; wait for {operations}")
}
