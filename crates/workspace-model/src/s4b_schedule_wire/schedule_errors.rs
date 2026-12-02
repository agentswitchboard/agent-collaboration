#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The closed, actionable schedule error: a stable code, the stage that refused, the class that
//! says what the caller can do, the identities involved, what changed and the next step. It
//! holds no free text, so it can never echo an instruction or a secret.
use super::{
    OperationId, ScheduleLifecycleState, ScheduleOperation, ScheduleRequestSubject, ScheduleRunId,
    ScheduleWireValueError,
};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fmt;
use workspace_ids::AutomationId;

const MAX_FIELD_NAME_BYTES: usize = 64;

/// A request field's wire name, such as `timing.at`: dotted camelCase words, at most 64 bytes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ScheduleFieldName(String);

impl ScheduleFieldName {
    pub fn new(name: &str) -> Result<Self, ScheduleWireValueError> {
        let word = |segment: &str| {
            let mut bytes = segment.bytes();
            bytes.next().is_some_and(|first| first.is_ascii_lowercase())
                && bytes.all(|byte| byte.is_ascii_alphanumeric())
        };
        if name.len() > MAX_FIELD_NAME_BYTES || !name.split('.').all(word) {
            return Err(ScheduleWireValueError {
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

impl TryFrom<String> for ScheduleFieldName {
    type Error = ScheduleWireValueError;
    fn try_from(name: String) -> Result<Self, Self::Error> {
        Self::new(&name)
    }
}

impl From<ScheduleFieldName> for String {
    fn from(name: ScheduleFieldName) -> Self {
        name.0
    }
}

impl JsonSchema for ScheduleFieldName {
    fn schema_name() -> Cow<'static, str> {
        "ScheduleFieldName".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string", "minLength": 1, "maxLength": MAX_FIELD_NAME_BYTES,
            "pattern": "^[a-z][A-Za-z0-9]*(\\.[a-z][A-Za-z0-9]*)*$"
        })
    }
}

/// What the caller can do about a failed operation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleErrorClass {
    /// The named field breaks a rule; fix it and send a new operation.
    InvalidRequest { field: ScheduleFieldName },
    /// The schedule or run named does not exist, or the caller may not see it.
    NotFound {},
    /// Only the creator, the target session or a person with owner rights may do this.
    NotPermitted {},
    /// The schedule is not in the state the operation needs.
    PreconditionFailed {
        current_state: ScheduleLifecycleState,
        required_state: ScheduleLifecycleState,
    },
    /// The thread is held by another schedule, or the operation id was used for another request.
    OperationConflict {},
    /// Central could not take the operation now; nothing changed. Retry the same operation id.
    BrieflyUnavailable {},
    /// Some of the operation's effects were saved; show the schedule before retrying.
    PartlyApplied {},
    /// Whether the operation was applied is not known; show the schedule before retrying.
    Uncertain {},
}

impl ScheduleErrorClass {
    /// What the class says about Central's state after the failure.
    #[must_use]
    pub fn what_changed(&self) -> ScheduleChangeExtent {
        match self {
            Self::InvalidRequest { .. }
            | Self::NotFound {}
            | Self::NotPermitted {}
            | Self::PreconditionFailed { .. }
            | Self::OperationConflict {}
            | Self::BrieflyUnavailable {} => ScheduleChangeExtent::Nothing,
            Self::PartlyApplied {} => ScheduleChangeExtent::SomeApplied,
            Self::Uncertain {} => ScheduleChangeExtent::Unknown,
        }
    }
}

/// Stable machine codes; their spelling never changes once released.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleErrorCode {
    InvalidField,
    /// Off the 5-minute grid, past, or an invalid cron or timezone; never rounded.
    InvalidTiming,
    TimeOutOfRange,
    /// The timing has no occurrence before the schedule's end.
    NoOccurrence,
    /// The target is another schedule's own thread; the error names that schedule.
    ThreadOwnedByAnotherSchedule,
    /// An own-thread schedule needs a thread no schedule uses; the error names the one there.
    ThreadAlreadyScheduled,
    UnauthorizedActor,
    ScheduleNotFound,
    RunNotFound,
    /// A finished schedule never fires again and cannot be changed or enabled.
    ScheduleFinished,
    OperationIdReused,
    CentralUnavailable,
    PartlyApplied,
    OutcomeUnknown,
}

/// Where the operation was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleErrorStage {
    Request,
    Authorization,
    Admission,
    Lifecycle,
    Link,
}

/// What changed in Central before the operation failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleChangeExtent {
    Nothing,
    SomeApplied,
    Unknown,
}

/// The one next step that resolves the failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleNextAction {
    /// Correct the named field and send with a new operation id.
    FixRequest,
    /// Show the schedule, then decide again with a new operation id.
    RefreshThenDecide,
    /// Send the same request again with the same operation id.
    RetrySameOperation,
    /// Target another session, or use the schedule that owns the thread.
    ChooseAnotherThread,
    /// Only the creator, the target session or the owner may do this.
    AskOwner,
    /// Nothing to do.
    NoneNeeded,
}

/// A failed schedule operation, closed and actionable. `whatChanged` is always the extent its
/// class states; a decoded error that says otherwise is refused.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleOperationError {
    pub code: ScheduleErrorCode,
    pub stage: ScheduleErrorStage,
    pub class: ScheduleErrorClass,
    /// The schedule the request named, or (for a refused create) the one that holds the thread.
    pub schedule_id: Option<AutomationId>,
    pub run_id: Option<ScheduleRunId>,
    pub operation_id: Option<OperationId>,
    pub what_changed: ScheduleChangeExtent,
    pub next_action: ScheduleNextAction,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScheduleOperationErrorFields {
    code: ScheduleErrorCode,
    stage: ScheduleErrorStage,
    class: ScheduleErrorClass,
    schedule_id: Option<AutomationId>,
    run_id: Option<ScheduleRunId>,
    operation_id: Option<OperationId>,
    what_changed: ScheduleChangeExtent,
    next_action: ScheduleNextAction,
}

impl<'de> Deserialize<'de> for ScheduleOperationError {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let fields = ScheduleOperationErrorFields::deserialize(input)?;
        if fields.what_changed != fields.class.what_changed() {
            return Err(serde::de::Error::custom(
                "whatChanged contradicts the error class",
            ));
        }
        Ok(Self {
            code: fields.code,
            stage: fields.stage,
            class: fields.class,
            schedule_id: fields.schedule_id,
            run_id: fields.run_id,
            operation_id: fields.operation_id,
            what_changed: fields.what_changed,
            next_action: fields.next_action,
        })
    }
}

impl ScheduleOperationError {
    /// The error for one operation, naming exactly the identities that operation carries.
    #[must_use]
    pub fn about(
        operation: &ScheduleOperation,
        code: ScheduleErrorCode,
        stage: ScheduleErrorStage,
        class: ScheduleErrorClass,
        next_action: ScheduleNextAction,
    ) -> Self {
        Self {
            code,
            stage,
            what_changed: class.what_changed(),
            class,
            schedule_id: operation.schedule_id().cloned(),
            run_id: operation.run_id().cloned(),
            operation_id: operation.operation_id().cloned(),
            next_action,
        }
    }

    /// Whether the error concerns the request the subject names: it repeats the request's
    /// operation id exactly, and every schedule or run the request named. An identity the
    /// request did not name may be added (a refused create names the schedule holding the
    /// thread).
    #[must_use]
    pub fn concerns(&self, subject: &ScheduleRequestSubject) -> bool {
        let agrees = |named: Option<&str>, asked: Option<&str>| match (named, asked) {
            (Some(named), Some(asked)) => named == asked,
            (None, Some(_)) => false,
            (Some(_) | None, None) => true,
        };
        self.operation_id == subject.operation_id
            && agrees(
                self.schedule_id.as_ref().map(AutomationId::as_str),
                subject.schedule_id.as_ref().map(AutomationId::as_str),
            )
            && agrees(
                self.run_id.as_ref().map(ScheduleRunId::as_str),
                subject.run_id.as_ref().map(ScheduleRunId::as_str),
            )
    }
}

fn wire_word(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(word)) => word,
        Ok(_) | Err(_) => "unnamed".to_owned(),
    }
}

impl fmt::Display for ScheduleOperationError {
    /// Codes, field names, states and identities only; never instruction text.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "schedule operation failed: {} at {}",
            wire_word(&self.code),
            wire_word(&self.stage)
        )?;
        match &self.class {
            ScheduleErrorClass::InvalidRequest { field } => {
                write!(formatter, "; invalid field {}", field.as_str())?;
            }
            ScheduleErrorClass::NotFound {} => formatter.write_str("; not found")?,
            ScheduleErrorClass::NotPermitted {} => formatter.write_str("; not permitted")?,
            ScheduleErrorClass::PreconditionFailed {
                current_state,
                required_state,
            } => write!(
                formatter,
                "; schedule is {}, needs {}",
                wire_word(current_state),
                wire_word(required_state)
            )?,
            ScheduleErrorClass::OperationConflict {} => formatter.write_str("; conflict")?,
            ScheduleErrorClass::BrieflyUnavailable {} => {
                formatter.write_str("; briefly unavailable")?;
            }
            ScheduleErrorClass::PartlyApplied {} => formatter.write_str("; partly applied")?,
            ScheduleErrorClass::Uncertain {} => formatter.write_str("; outcome uncertain")?,
        }
        if let Some(schedule_id) = &self.schedule_id {
            write!(formatter, "; schedule {schedule_id}")?;
        }
        if let Some(run_id) = &self.run_id {
            write!(formatter, "; run {}", run_id.as_str())?;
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

impl std::error::Error for ScheduleOperationError {}
