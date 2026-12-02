#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The closed, actionable wake error (R12): a stable code, the stage that refused, the class
//! that says what the caller can do, the identities involved, what changed and the next step.
//! It holds no free text, so it can never echo a message body or a secret.
use super::schema_mirrors::WakeStateSchema;
use super::wake_answers::WakeDeliveryState;
use super::{OperationId, WakeOperation, WakeRequestSubject};
use crate::automation_timing::{DeliveryId, WakeState};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fmt;
use workspace_ids::WakeId;

const MAX_FIELD_NAME_BYTES: usize = 64;

/// A request field's wire name, such as `timing.at`: dotted camelCase words, at most 64 bytes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct WakeFieldName(String);

impl WakeFieldName {
    pub fn new(name: &str) -> Result<Self, super::WakeWireValueError> {
        let word = |segment: &str| {
            let mut bytes = segment.bytes();
            bytes.next().is_some_and(|first| first.is_ascii_lowercase())
                && bytes.all(|byte| byte.is_ascii_alphanumeric())
        };
        if name.len() > MAX_FIELD_NAME_BYTES || !name.split('.').all(word) {
            return Err(super::WakeWireValueError {
                field: "field",
                requirement: "must be a dotted camelCase field name of at most 64 bytes",
            });
        }
        Ok(Self(name.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for WakeFieldName {
    type Error = super::WakeWireValueError;
    fn try_from(name: String) -> Result<Self, Self::Error> {
        Self::new(&name)
    }
}

impl From<WakeFieldName> for String {
    fn from(name: WakeFieldName) -> Self {
        name.0
    }
}

impl JsonSchema for WakeFieldName {
    fn schema_name() -> Cow<'static, str> {
        "WakeFieldName".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string", "minLength": 1, "maxLength": MAX_FIELD_NAME_BYTES,
            "pattern": "^[a-z][A-Za-z0-9]*(\\.[a-z][A-Za-z0-9]*)*$"
        })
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
    /// Central could not take the operation now; nothing changed. Retry the same operation id.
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
    /// Send the same request again with the same operation id.
    RetrySameOperation,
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
/// extent its class states; a decoded error that says otherwise is refused.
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
    #[must_use]
    pub fn about(
        operation: &WakeOperation,
        code: WakeErrorCode,
        stage: WakeErrorStage,
        class: WakeErrorClass,
        next_action: WakeNextAction,
    ) -> Self {
        Self {
            code,
            stage,
            what_changed: class.what_changed(),
            class,
            wake_id: operation.wake_id().cloned(),
            delivery_id: operation.delivery_id().cloned(),
            operation_id: operation.operation_id().cloned(),
            next_action,
        }
    }

    /// The error for a first-fire wait on one wake.
    #[must_use]
    pub fn about_wait(
        wake_id: &WakeId,
        code: WakeErrorCode,
        stage: WakeErrorStage,
        class: WakeErrorClass,
        next_action: WakeNextAction,
    ) -> Self {
        Self {
            code,
            stage,
            what_changed: class.what_changed(),
            class,
            wake_id: Some(wake_id.clone()),
            delivery_id: None,
            operation_id: None,
            next_action,
        }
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
