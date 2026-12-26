#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The closed, actionable wake error (R12): a stable code, the stage that refused, the class
//! that says what the caller can do, the identities involved, what changed and the next step.
//! It holds no free text, so it can never echo a message body or a secret.
use super::wake_error_class::{
    NextActionMismatch, WakeChangeExtent, WakeErrorClass, WakeNextAction,
};
use super::{OperationId, WakeOperation, WakeRequestSubject};
use crate::automation_timing::DeliveryId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;
use workspace_ids::WakeId;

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
    RecipientSessionMissing,
    RecipientSessionEnded,
    RecipientSessionClosed,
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

/// A failed wake operation, closed and actionable (R12, U11). `whatChanged` is always the
/// extent its class states and `nextAction` a step its class allows: `showOperation` and
/// `retrySameOperation` only when it names the operation. Which resend fits is the request's
/// to say: a write's error never says `retryRequest`, and a read's (an operation lookup's
/// included, though it names the id it looks up) never `retrySameOperation` or
/// `showOperation`. A decoded or built error that says otherwise is refused.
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
    /// The error for one operation, naming exactly the identities that operation carries, with
    /// a next step that both the class and the operation's kind allow.
    pub fn about(
        operation: &WakeOperation,
        code: WakeErrorCode,
        stage: WakeErrorStage,
        class: WakeErrorClass,
        next_action: WakeNextAction,
    ) -> Result<Self, NextActionMismatch> {
        NextActionMismatch::check(&class, next_action, operation.operation_id())?;
        NextActionMismatch::check_for_kind(operation.kind(), next_action)?;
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
    /// operation id exactly, and every wake or delivery the request named, and its next step is
    /// one that request's kind allows, as [`Self::about`] always makes it. Only an identity the
    /// request did not name may be added (a refused send names the existing wake that holds the
    /// target's slot).
    #[must_use]
    pub fn concerns(&self, subject: &WakeRequestSubject) -> bool {
        let agrees = |named: Option<&str>, asked: Option<&str>| match (named, asked) {
            (Some(named), Some(asked)) => named == asked,
            (None, Some(_)) => false,
            (Some(_) | None, None) => true,
        };
        self.operation_id == subject.operation_id
            && NextActionMismatch::check_for_kind(subject.kind, self.next_action).is_ok()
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
