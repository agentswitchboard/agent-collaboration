//! Provider-session commands shared by client-facing protocol adapters.
//!
//! The Host supplies the implementation. This crate owns the interface so no
//! front door needs to know the provider runtime or ACP SDK.
use collaboration_protocol::{ConversationOperationFailure, ConversationOperationFailureKind};
use message_board::{Identity, SessionEndpointRef, SessionRef};
use std::{borrow::Cow, future::Future, path::PathBuf, pin::Pin};

pub type CommandFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, CommandFailure>> + Send + 'a>>;

/// The face and Host share the validated provider-neutral content vocabulary.
pub use session_event_model::PromptContent as CommandContent;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionSettingsCommand {
    pub model: Option<String>,
    pub mode: Option<String>,
    pub effort: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreateSessionCommand {
    pub endpoint: SessionEndpointRef,
    pub working_directory: PathBuf,
    pub settings: SessionSettingsCommand,
    pub actor: Identity,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PromptSessionCommand {
    pub target: SessionRef,
    pub input_id: session_event_model::InputId,
    pub submission: session_event_model::ProviderSubmission,
    pub actor: Identity,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SteerSessionCommand {
    pub target: SessionRef,
    pub input_id: session_event_model::InputId,
    pub expected_turn_id: String,
    pub intent: SessionSteerIntent,
    pub submission: session_event_model::ProviderSubmission,
    pub actor: Identity,
}

/// Whether the caller requested a steer or let automatic placement choose it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionSteerIntent {
    Named,
    Auto,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueInputCommand {
    pub target: SessionRef,
    pub submission: session_event_model::ProviderSubmission,
    pub actor: Identity,
}

/// How a queued input left its session's line (D1 R14).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QueuedInputOutcome {
    /// The real turn that started with this input.
    Started { turn_id: String },
    /// It was never sent, and why.
    NotSent { reason: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueuedSessionInput {
    pub input_id: String,
    pub position: u64,
    pub preview: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionTurnHandle {
    pub turn_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionSteerOutcome {
    Injected { turn_id: String },
    StartedNewTurn { turn_id: String },
    PromptRequired,
    Failed { reason: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CancelTurn {
    Named(String),
    Current,
}

impl CancelTurn {
    /// Returns the caller's stale turn ID when the running turn must be left alone.
    #[must_use]
    pub fn mismatched_name(self, running: &str) -> Option<String> {
        match self {
            Self::Named(expected) if expected != running => Some(expected),
            Self::Named(_) | Self::Current => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CancelSessionCommand {
    pub target: SessionRef,
    pub actor: Identity,
    pub turn: CancelTurn,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionTargetCommand {
    pub target: SessionRef,
    pub actor: Identity,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetSessionSettingCommand {
    pub target: SessionRef,
    pub setting_id: String,
    pub value: String,
    pub intent: session_event_model::SettingApplicationIntent,
    pub expected_model: Option<String>,
    pub actor: Identity,
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum CommandFailure {
    #[error("{message}")]
    WorkspaceChoice {
        kind: ConversationOperationFailureKind,
        allowed_count: usize,
        message: String,
    },
    #[error("new session settings are invalid")]
    InvalidCreateSetting {
        target: Option<collaboration_protocol::SessionRef>,
        detail: Box<collaboration_protocol::InvalidProviderSetting>,
    },
    #[error("session was created without all requested settings")]
    CreatedWithoutSettings {
        target: Box<collaboration_protocol::SessionRef>,
        applied: Vec<collaboration_protocol::AppliedProviderSetting>,
        failed: Vec<collaboration_protocol::FailedProviderSetting>,
        not_applied: Vec<collaboration_protocol::NotAppliedProviderSetting>,
    },
    #[error("skill selection is invalid or stale")]
    InvalidSelection,
    #[error("session not found")]
    SessionNotFound,
    #[error("operation is unsupported")]
    Unsupported,
    #[error("operation is unsupported: {operation}")]
    UnsupportedOperation { operation: &'static str },
    #[error("session is busy")]
    Busy,
    #[error("session has no active turn")]
    NoActiveTurn,
    #[error("expected active turn id `{expected}` but found `{actual}`")]
    TurnMismatch { expected: String, actual: String },
    #[error("session settings are unresolved")]
    SettingsUnresolved,
    #[error("setting context changed")]
    SettingsContextChanged,
    #[error("content type is unsupported: {0}")]
    UnsupportedContent(&'static str),
    #[error("setting value is invalid")]
    InvalidSetting { advertised: Vec<String> },
    #[error("actor is not authorized")]
    UnauthorizedActor,
    #[error("provider command failed")]
    ProviderFailure,
    #[error("{reason}")]
    RestoreFailed { reason: String },
    #[error("{}", String::from(.0.message.clone()))]
    ProviderOperation(Box<ConversationOperationFailure>),
    #[error("{}", String::from(.0.message.clone()))]
    ProviderSteerOperation(Box<ConversationOperationFailure>),
}

impl CommandFailure {
    /// The provider's operation answer, when this error came from one.
    pub fn operation_failure(&self) -> Option<&ConversationOperationFailure> {
        match self {
            Self::ProviderOperation(failure) | Self::ProviderSteerOperation(failure) => {
                Some(failure)
            }
            _ => None,
        }
    }

    /// Classify an operation failure for command control flow and protocol error codes.
    pub fn classification(&self) -> Cow<'_, Self> {
        let Some(failure) = self.operation_failure() else {
            return Cow::Borrowed(self);
        };
        use ConversationOperationFailureKind as Kind;
        Cow::Owned(match failure.kind {
            Kind::CannotSteer if matches!(self, Self::ProviderSteerOperation(_)) => {
                Self::UnsupportedOperation { operation: "steer" }
            }
            Kind::StaleGeneration if matches!(self, Self::ProviderSteerOperation(_)) => Self::Busy,
            Kind::InvalidRequest => Self::InvalidSelection,
            Kind::NotFound | Kind::ProviderSessionNotFound => Self::SessionNotFound,
            Kind::Busy => Self::Busy,
            Kind::NoActiveTurn => Self::NoActiveTurn,
            Kind::NotAuthorized => Self::UnauthorizedActor,
            Kind::SessionClosed | Kind::SessionArchived => Self::RestoreFailed {
                reason: String::from(failure.message.clone()),
            },
            Kind::UnsupportedCapability => Self::Unsupported,
            Kind::SettingsUnresolved => Self::SettingsUnresolved,
            Kind::InvalidSetting => match &failure.invalid_setting {
                Some(detail) => Self::InvalidCreateSetting {
                    target: failure.target.clone(),
                    detail: Box::new(detail.clone()),
                },
                None => Self::InvalidSetting {
                    advertised: Vec::new(),
                },
            },
            Kind::Overloaded
            | Kind::AuthenticationRequired
            | Kind::PermissionRejected
            | Kind::Unavailable
            | Kind::ProviderRejected
            | Kind::ProtocolViolation
            | Kind::OutcomeUnknown
            | Kind::CannotSteer
            | Kind::CrossWorkspaceDelegateDenied
            | Kind::MachineOwnerNotMember
            | Kind::CreatorNotAllowed
            | Kind::Ambiguous
            | Kind::DefaultNotAllowed
            | Kind::NoAllowedWorkspace
            | Kind::LegacySettingsSection
            | Kind::StaleGeneration => Self::ProviderFailure,
        })
    }
}

/// Commands have distinct results and all carry the identity of the caller.
/// Read-side history and live events belong to the session event hub.
pub trait SessionCommandPort: Send + Sync {
    fn create(&self, command: CreateSessionCommand) -> CommandFuture<'_, SessionRef>;
    /// Activates a stored Session after resetting the hub's replay epoch.
    fn load_session(&self, command: SessionTargetCommand) -> CommandFuture<'_, ()>;
    /// Activates a stored Session without historical replay.
    fn resume_session(&self, command: SessionTargetCommand) -> CommandFuture<'_, ()>;
    fn prompt(&self, command: PromptSessionCommand) -> CommandFuture<'_, SessionTurnHandle>;
    fn compact(&self, command: SessionTargetCommand) -> CommandFuture<'_, SessionTurnHandle>;
    fn steer(&self, command: SteerSessionCommand) -> CommandFuture<'_, SessionSteerOutcome>;
    fn queue_add(&self, command: QueueInputCommand) -> CommandFuture<'_, QueuedSessionInput>;
    /// Waits until a queued input starts a turn or leaves its line unsent.
    /// Started comes only from the real TurnStarted carrying the input ID.
    fn queue_outcome(
        &self,
        _target: SessionRef,
        _input_id: session_event_model::InputId,
    ) -> CommandFuture<'_, QueuedInputOutcome> {
        Box::pin(async { Err(CommandFailure::Unsupported) })
    }
    fn queue_list(
        &self,
        command: SessionTargetCommand,
    ) -> CommandFuture<'_, Vec<QueuedSessionInput>>;
    fn queue_cancel(
        &self,
        command: SessionTargetCommand,
        input_id: String,
    ) -> CommandFuture<'_, ()>;
    fn cancel(&self, command: CancelSessionCommand) -> CommandFuture<'_, ()>;
    fn close(&self, command: SessionTargetCommand) -> CommandFuture<'_, ()>;
    fn set_setting(&self, command: SetSessionSettingCommand) -> CommandFuture<'_, ()>;
}

#[cfg(test)]
#[path = "session_command_port_test.rs"]
mod tests;
