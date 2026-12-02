#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The closed, actionable wake error (R12): a stable code, the stage that refused, the class
//! that says what the caller can do, the identities involved, what changed and the next step.
//! It holds no free text, so it can never echo a message body or a secret.
use super::schema_mirrors::WakeStateSchema;
use super::wake_views::WakeDeliveryState;
use super::{OperationId, WakeOperation, WakeRequestSubject};
use crate::automation_timing::{DeliveryId, WakeState};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;
use workspace_ids::WakeId;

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
    /// The error says to send a read again, but names a write's operation id: a write is
    /// resent only with that id, so it is never applied twice.
    #[error("the next action resends a write without its operation id")]
    WriteNeedsItsOperationId,
}

impl NextActionMismatch {
    /// Whether `next_action` is a step the caller can take for an error of `class` that names
    /// `operation_id`: one the class allows, an operation lookup or a resend with the same id
    /// only for a named operation, and a plain resend only for a read or wait, which has none.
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
            (WakeNextAction::RetryRequest, Some(_)) => Err(Self::WriteNeedsItsOperationId),
            (WakeNextAction::ShowOperation | WakeNextAction::RetrySameOperation, Some(_))
            | (WakeNextAction::RetryRequest, None)
            | (
                WakeNextAction::FixRequest
                | WakeNextAction::RefreshThenDecide
                | WakeNextAction::UseSchedule
                | WakeNextAction::AskOwner
                | WakeNextAction::NoneNeeded,
                Some(_) | None,
            ) => Ok(()),
        }
    }
}

/// Stable machine codes; their spelling never changes once released.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WakeErrorCode {
    InvalidField,
    TimingOffGrid,
    TimingBeyondSevenDays,
    TimingNotInFuture,
    TimeOutOfRange,
    ExpiryRequired,
    LifetimeTooLong,
    NoOccurrence,
    WakeExists,
    NotAuthorized,
    WakeNotFound,
    DeliveryNotFound,
    OperationNotFound,
    InvalidState,
    ChangeMoved,
    OperationIdReused,
    DeliverySuperseded,
    DeliveryAlreadyOpen,
    WakeExpired,
    WaitLimitReached,
    CentralUnavailable,
    PartlyApplied,
    OutcomeUnknown,
}

/// Where the operation was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WakeErrorStage {
    Request,
    Authorization,
    Admission,
    Lifecycle,
    Delivery,
    Link,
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
    /// Send the same request again with the same operation id; only a write has one.
    RetrySameOperation,
    /// Send the same read or wait again; it records no operation id.
    RetryRequest,
    /// Show the operation to learn what it did.
    ShowOperation,
    /// The work outlives a wake (7 days); arrange a schedule instead.
    UseSchedule,
    /// Only the owner or the wake's creator may do this.
    AskOwner,
    /// Nothing to do.
    NoneNeeded,
}

/// A failed wake operation, closed and actionable (R12, U11). `whatChanged` is always the
/// extent its class states and `nextAction` a step its class allows: `showOperation` and
/// `retrySameOperation` only when it names the operation, `retryRequest` only for a read or a
/// wait, which has none. A decoded or built error that says otherwise is refused.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeOperationError {
    pub code: WakeErrorCode,
    pub stage: WakeErrorStage,
    pub class: WakeErrorClass,
    pub wake_id: Option<WakeId>,
    pub delivery_id: Option<DeliveryId>,
    pub operation_id: Option<OperationId>,
    pub what_changed: WakeChangeExtent,
    pub next_action: WakeNextAction,
}

/// The error's fields before the class and extent are checked against each other.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WakeOperationErrorFields {
    code: WakeErrorCode,
    stage: WakeErrorStage,
    class: WakeErrorClass,
    wake_id: Option<WakeId>,
    delivery_id: Option<DeliveryId>,
    operation_id: Option<OperationId>,
    what_changed: WakeChangeExtent,
    next_action: WakeNextAction,
}

impl<'de> Deserialize<'de> for WakeOperationError {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let fields = WakeOperationErrorFields::deserialize(input)?;
        if fields.what_changed != fields.class.what_changed() {
            return Err(serde::de::Error::custom(
                "whatChanged contradicts the error class",
            ));
        }
        NextActionMismatch::check(
            &fields.class,
            fields.next_action,
            fields.operation_id.as_ref(),
        )
        .map_err(serde::de::Error::custom)?;
        Ok(Self {
            code: fields.code,
            stage: fields.stage,
            class: fields.class,
            wake_id: fields.wake_id,
            delivery_id: fields.delivery_id,
            operation_id: fields.operation_id,
            what_changed: fields.what_changed,
            next_action: fields.next_action,
        })
    }
}

impl WakeOperationError {
    /// The error for one operation, naming exactly the identities that operation carries.
    pub fn about(
        operation: &WakeOperation,
        code: WakeErrorCode,
        stage: WakeErrorStage,
        class: WakeErrorClass,
        next_action: WakeNextAction,
    ) -> Result<Self, NextActionMismatch> {
        NextActionMismatch::check(&class, next_action, operation.operation_id())?;
        Ok(Self {
            code,
            stage,
            what_changed: class.what_changed(),
            class,
            wake_id: operation.wake_id().cloned(),
            delivery_id: operation.delivery_id().cloned(),
            operation_id: operation.operation_id().cloned(),
            next_action,
        })
    }

    /// The error for a first-fire wait on one wake. A wait is a read and records no
    /// operation, so it never sends the caller to show one: an uncertain wait is refused.
    pub fn about_wait(
        wake_id: &WakeId,
        code: WakeErrorCode,
        stage: WakeErrorStage,
        class: WakeErrorClass,
        next_action: WakeNextAction,
    ) -> Result<Self, NextActionMismatch> {
        NextActionMismatch::check(&class, next_action, None)?;
        Ok(Self {
            code,
            stage,
            what_changed: class.what_changed(),
            class,
            wake_id: Some(wake_id.clone()),
            delivery_id: None,
            operation_id: None,
            next_action,
        })
    }

    /// Whether the error concerns the request the subject names: it repeats the request's
    /// operation id exactly, and every wake or delivery the request named, as [`Self::about`]
    /// always does. Only an identity the request did not name may be added (a refused send
    /// names the existing wake that holds the target's slot).
    #[must_use]
    pub fn concerns(&self, subject: &WakeRequestSubject) -> bool {
        let agrees = |named: Option<&str>, asked: Option<&str>| match (named, asked) {
            (Some(named), Some(asked)) => named == asked,
            (None, Some(_)) => false,
            (Some(_) | None, None) => true,
        };
        self.operation_id == subject.operation_id
            && agrees(
                self.wake_id.as_ref().map(WakeId::as_str),
                subject.wake_id.as_ref().map(WakeId::as_str),
            )
            && agrees(
                self.delivery_id.as_ref().map(DeliveryId::as_str),
                subject.delivery_id.as_ref().map(DeliveryId::as_str),
            )
    }
}

fn wire_word(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(word)) => word,
        Ok(_) | Err(_) => "unnamed".to_owned(),
    }
}

impl fmt::Display for WakeOperationError {
    /// Codes, field names and identities only; never request text.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "wake operation failed: {} at {}",
            wire_word(&self.code),
            wire_word(&self.stage)
        )?;
        match &self.class {
            WakeErrorClass::InvalidRequest { field } => {
                write!(formatter, "; invalid field {}", field.as_str())?;
            }
            WakeErrorClass::PreconditionFailed { .. } => {
                formatter.write_str("; precondition failed")?
            }
            WakeErrorClass::OperationConflict {} => formatter.write_str("; operation conflict")?,
            WakeErrorClass::BrieflyUnavailable {} => {
                formatter.write_str("; briefly unavailable")?
            }
            WakeErrorClass::PartlyApplied {} => formatter.write_str("; partly applied")?,
            WakeErrorClass::Uncertain {} => formatter.write_str("; outcome uncertain")?,
        }
        if let Some(wake_id) = &self.wake_id {
            write!(formatter, "; wake {wake_id}")?;
        }
        if let Some(delivery_id) = &self.delivery_id {
            write!(formatter, "; delivery {}", delivery_id.as_str())?;
        }
        if let Some(operation_id) = &self.operation_id {
            write!(formatter, "; operation {}", operation_id.as_str())?;
        }
        write!(
            formatter,
            "; changed: {}; next: {}",
            wire_word(&self.what_changed),
            wire_word(&self.next_action)
        )
    }
}

impl std::error::Error for WakeOperationError {}
