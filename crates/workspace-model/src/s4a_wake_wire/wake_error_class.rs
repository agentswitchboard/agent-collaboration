#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! What a wake error lets the caller do (R12): the class of failure, what it says changed,
//! the one next step, and the rules that keep that step one the caller can take. A step is
//! checked twice: against the error alone (its class and the operation id it names), and
//! against the request it answers, since only the request says whether the id it names is a
//! write's own or the id an operation lookup asked about.
use super::schema_mirrors::WakeStateSchema;
use super::wake_views::WakeDeliveryState;
use super::{OperationId, WakeOperationKind};
use crate::automation_timing::WakeState;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Every wake request field an invalid-request error may name. A closed list: an error can
/// never carry a request value (a message, a token) where a field name belongs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum WakeFieldName {
    #[serde(rename = "target")]
    Target,
    #[serde(rename = "target.machineId")]
    TargetMachineId,
    #[serde(rename = "target.sessionId")]
    TargetSessionId,
    #[serde(rename = "timing")]
    Timing,
    #[serde(rename = "timing.at")]
    TimingAt,
    #[serde(rename = "timing.seconds")]
    TimingSeconds,
    #[serde(rename = "timing.expression")]
    TimingExpression,
    #[serde(rename = "timing.timezone")]
    TimingTimezone,
    #[serde(rename = "expiry")]
    Expiry,
    #[serde(rename = "expiry.at")]
    ExpiryAt,
    #[serde(rename = "expiry.seconds")]
    ExpirySeconds,
    #[serde(rename = "text")]
    Text,
    #[serde(rename = "deliveryMode")]
    DeliveryMode,
    #[serde(rename = "generationGuard")]
    GenerationGuard,
    #[serde(rename = "onExisting")]
    OnExisting,
    #[serde(rename = "state")]
    State,
    #[serde(rename = "limit")]
    Limit,
    #[serde(rename = "afterWakeId")]
    AfterWakeId,
    #[serde(rename = "wakeId")]
    WakeId,
    #[serde(rename = "expectedChangeId")]
    ExpectedChangeId,
    #[serde(rename = "deliveryId")]
    DeliveryId,
    #[serde(rename = "afterDeliveryId")]
    AfterDeliveryId,
    #[serde(rename = "operationId")]
    OperationId,
    #[serde(rename = "waitId")]
    WaitId,
    #[serde(rename = "timeoutSeconds")]
    TimeoutSeconds,
    #[serde(rename = "afterCursor")]
    AfterCursor,
}

impl WakeFieldName {
    /// The field's wire name, as an error prints it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Target => "target",
            Self::TargetMachineId => "target.machineId",
            Self::TargetSessionId => "target.sessionId",
            Self::Timing => "timing",
            Self::TimingAt => "timing.at",
            Self::TimingSeconds => "timing.seconds",
            Self::TimingExpression => "timing.expression",
            Self::TimingTimezone => "timing.timezone",
            Self::Expiry => "expiry",
            Self::ExpiryAt => "expiry.at",
            Self::ExpirySeconds => "expiry.seconds",
            Self::Text => "text",
            Self::DeliveryMode => "deliveryMode",
            Self::GenerationGuard => "generationGuard",
            Self::OnExisting => "onExisting",
            Self::State => "state",
            Self::Limit => "limit",
            Self::AfterWakeId => "afterWakeId",
            Self::WakeId => "wakeId",
            Self::ExpectedChangeId => "expectedChangeId",
            Self::DeliveryId => "deliveryId",
            Self::AfterDeliveryId => "afterDeliveryId",
            Self::OperationId => "operationId",
            Self::WaitId => "waitId",
            Self::TimeoutSeconds => "timeoutSeconds",
            Self::AfterCursor => "afterCursor",
        }
    }
}

/// A state a precondition names: a wake's life state or a delivery's state.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "subject",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WakeObservedState {
    Wake {
        #[schemars(with = "WakeStateSchema")]
        state: WakeState,
    },
    Delivery {
        state: WakeDeliveryState,
    },
}

/// What the caller can do about a failed operation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WakeErrorClass {
    /// The named field breaks a rule; fix it and send a new operation.
    InvalidRequest { field: WakeFieldName },
    /// The wake or delivery is not in the state the operation needs.
    PreconditionFailed {
        current_state: WakeObservedState,
        required_state: WakeObservedState,
    },
    /// The operation id was already used for a different request, or the expected change moved.
    OperationConflict {},
    /// Central could not take the operation now; nothing changed. Retry a write with the same
    /// operation id, or send a read or wait again.
    BrieflyUnavailable {},
    /// Some of the operation's effects were saved; show the operation before retrying.
    PartlyApplied {},
    /// Whether the operation was applied is not known; show the operation before retrying.
    Uncertain {},
}

impl WakeErrorClass {
    /// What the class says about Central's state after the failure.
    #[must_use]
    pub fn what_changed(&self) -> WakeChangeExtent {
        match self {
            Self::InvalidRequest { .. }
            | Self::PreconditionFailed { .. }
            | Self::OperationConflict {}
            | Self::BrieflyUnavailable {} => WakeChangeExtent::Nothing,
            Self::PartlyApplied {} => WakeChangeExtent::SomeApplied,
            Self::Uncertain {} => WakeChangeExtent::Unknown,
        }
    }

    /// Whether `action` is a step this class allows. An operation whose outcome is unknown or
    /// partly saved is looked up before anything else: it is never retried blind and never
    /// called settled. Only a class that changed nothing for a passing reason is retried as is.
    #[must_use]
    pub fn allows_next_action(&self, action: WakeNextAction) -> bool {
        use WakeNextAction as Next;
        match (self, action) {
            (
                Self::InvalidRequest { .. },
                Next::FixRequest | Next::UseSchedule | Next::AskOwner,
            )
            | (
                Self::PreconditionFailed { .. },
                Next::RefreshThenDecide | Next::AskOwner | Next::UseSchedule | Next::NoneNeeded,
            )
            | (
                Self::OperationConflict {},
                Next::RefreshThenDecide | Next::ShowOperation | Next::AskOwner,
            )
            | (Self::BrieflyUnavailable {}, Next::RetrySameOperation | Next::RetryRequest)
            | (Self::PartlyApplied {}, Next::ShowOperation | Next::RefreshThenDecide)
            | (Self::Uncertain {}, Next::ShowOperation) => true,
            (
                Self::InvalidRequest { .. },
                Next::RefreshThenDecide
                | Next::RetrySameOperation
                | Next::RetryRequest
                | Next::ShowOperation
                | Next::NoneNeeded,
            )
            | (
                Self::PreconditionFailed { .. },
                Next::FixRequest
                | Next::RetrySameOperation
                | Next::RetryRequest
                | Next::ShowOperation,
            )
            | (
                Self::OperationConflict {},
                Next::FixRequest
                | Next::RetrySameOperation
                | Next::RetryRequest
                | Next::UseSchedule
                | Next::NoneNeeded,
            )
            | (
                Self::BrieflyUnavailable {},
                Next::FixRequest
                | Next::RefreshThenDecide
                | Next::ShowOperation
                | Next::UseSchedule
                | Next::AskOwner
                | Next::NoneNeeded,
            )
            | (
                Self::PartlyApplied {},
                Next::FixRequest
                | Next::RetrySameOperation
                | Next::RetryRequest
                | Next::UseSchedule
                | Next::AskOwner
                | Next::NoneNeeded,
            )
            | (
                Self::Uncertain {},
                Next::FixRequest
                | Next::RefreshThenDecide
                | Next::RetrySameOperation
                | Next::RetryRequest
                | Next::UseSchedule
                | Next::AskOwner
                | Next::NoneNeeded,
            ) => false,
        }
    }
}

/// What changed in Central before the operation failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WakeChangeExtent {
    Nothing,
    SomeApplied,
    Unknown,
}

/// The one next step that resolves the failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WakeNextAction {
    /// Correct the named field and send with a new operation id.
    FixRequest,
    /// Show the wake or delivery, then decide again with a new operation id.
    RefreshThenDecide,
    /// Send the same write again with its same operation id; only a write has its own.
    RetrySameOperation,
    /// Send the same read or wait again as it is; it records no operation of its own (an
    /// operation lookup repeats the id it looks up).
    RetryRequest,
    /// Show the operation to learn what it did; only a write's operation is recorded.
    ShowOperation,
    /// The work outlives a wake (7 days); arrange a schedule instead.
    UseSchedule,
    /// Only the owner or the wake's creator may do this.
    AskOwner,
    /// Nothing to do.
    NoneNeeded,
}

/// An error whose next action the caller could not take.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum NextActionMismatch {
    /// The class does not allow the action, such as retrying an uncertain write.
    #[error("the next action contradicts the error class")]
    ClassForbidsAction,
    /// The error sends the caller to show an operation but names none: a read, and a
    /// first-fire wait, record no operation to look up.
    #[error("the next action shows an operation the error does not name")]
    NoOperationToShow,
    /// The error says to resend with the same operation id but names none: a read, and a
    /// first-fire wait, carry none.
    #[error("the next action resends an operation id the error does not name")]
    NoOperationToRetry,
    /// The error answers a write but says to send it again as a read: a write is resent only
    /// with its operation id, so it is never applied twice.
    #[error("the next action resends a write without its operation id")]
    WriteNeedsItsOperationId,
    /// The error answers a read but says to resend it with the same operation id: the only id
    /// a read names is one an operation lookup asks about, never one of its own.
    #[error("the next action resends a read as if it were a recorded operation")]
    ReadCannotRetryOperation,
    /// The error answers a read but sends the caller to show an operation: a read records
    /// none, and a failed operation lookup cannot be resolved by looking itself up.
    #[error("the next action shows an operation a read never recorded")]
    ReadCannotShowOperation,
}

impl NextActionMismatch {
    /// Whether the error alone can be right to say `next_action`: one its class allows, and an
    /// operation lookup or a resend with the same id only when it names an operation. A plain
    /// resend is allowed whatever it names, since an operation lookup names the id it looks up;
    /// which of the two a request takes is [`Self::check_for_kind`]'s to say.
    pub fn check(
        class: &WakeErrorClass,
        next_action: WakeNextAction,
        operation_id: Option<&OperationId>,
    ) -> Result<(), Self> {
        if !class.allows_next_action(next_action) {
            return Err(Self::ClassForbidsAction);
        }
        match (next_action, operation_id) {
            (WakeNextAction::ShowOperation, None) => Err(Self::NoOperationToShow),
            (WakeNextAction::RetrySameOperation, None) => Err(Self::NoOperationToRetry),
            (WakeNextAction::ShowOperation | WakeNextAction::RetrySameOperation, Some(_))
            | (
                WakeNextAction::RetryRequest
                | WakeNextAction::FixRequest
                | WakeNextAction::RefreshThenDecide
                | WakeNextAction::UseSchedule
                | WakeNextAction::AskOwner
                | WakeNextAction::NoneNeeded,
                Some(_) | None,
            ) => Ok(()),
        }
    }

    /// Whether `next_action` is a step the caller of a request of `kind` can take: a write is
    /// resent only with its own operation id, and a read (an operation lookup included) only
    /// as it is, never looked up as an operation.
    pub fn check_for_kind(
        kind: WakeOperationKind,
        next_action: WakeNextAction,
    ) -> Result<(), Self> {
        if kind.is_write() {
            return Self::check_for_write(next_action);
        }
        match next_action {
            WakeNextAction::RetrySameOperation => Err(Self::ReadCannotRetryOperation),
            WakeNextAction::ShowOperation => Err(Self::ReadCannotShowOperation),
            WakeNextAction::FixRequest
            | WakeNextAction::RefreshThenDecide
            | WakeNextAction::RetryRequest
            | WakeNextAction::UseSchedule
            | WakeNextAction::AskOwner
            | WakeNextAction::NoneNeeded => Ok(()),
        }
    }

    /// Whether `next_action` is a step the caller of a write can take: anything but a resend
    /// without its operation id.
    pub fn check_for_write(next_action: WakeNextAction) -> Result<(), Self> {
        match next_action {
            WakeNextAction::RetryRequest => Err(Self::WriteNeedsItsOperationId),
            WakeNextAction::FixRequest
            | WakeNextAction::RefreshThenDecide
            | WakeNextAction::RetrySameOperation
            | WakeNextAction::ShowOperation
            | WakeNextAction::UseSchedule
            | WakeNextAction::AskOwner
            | WakeNextAction::NoneNeeded => Ok(()),
        }
    }
}
