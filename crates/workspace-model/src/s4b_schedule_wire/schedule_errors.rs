#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The closed, actionable schedule error: a stable code, the stage that refused, the class that
//! says what the caller can do, the identities involved, what changed and the next step. It
//! holds no free text, so it can never echo an instruction or a secret.
use super::{
    OperationId, ScheduleLifecycleState, ScheduleOperation, ScheduleRequestSubject, ScheduleRunId,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;
use workspace_ids::AutomationId;

/// Every schedule request field an invalid-request error may name. A closed list: an error can
/// never carry a request value (an instruction, a token) where a field name belongs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum ScheduleFieldName {
    #[serde(rename = "target")]
    Target,
    #[serde(rename = "target.machineId")]
    TargetMachineId,
    #[serde(rename = "target.sessionId")]
    TargetSessionId,
    #[serde(rename = "threadOwnership")]
    ThreadOwnership,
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
    #[serde(rename = "endsAt")]
    EndsAt,
    #[serde(rename = "endsAt.at")]
    EndsAtAt,
    #[serde(rename = "instruction")]
    Instruction,
    #[serde(rename = "runTimeoutSeconds")]
    RunTimeoutSeconds,
    #[serde(rename = "operationId")]
    OperationId,
    #[serde(rename = "scheduleId")]
    ScheduleId,
    #[serde(rename = "runId")]
    RunId,
    #[serde(rename = "state")]
    State,
    #[serde(rename = "creator")]
    Creator,
    #[serde(rename = "limit")]
    Limit,
    #[serde(rename = "afterScheduleId")]
    AfterScheduleId,
    #[serde(rename = "afterRunId")]
    AfterRunId,
}

impl ScheduleFieldName {
    /// The field's wire name, as an error prints it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Target => "target",
            Self::TargetMachineId => "target.machineId",
            Self::TargetSessionId => "target.sessionId",
            Self::ThreadOwnership => "threadOwnership",
            Self::Timing => "timing",
            Self::TimingAt => "timing.at",
            Self::TimingSeconds => "timing.seconds",
            Self::TimingExpression => "timing.expression",
            Self::TimingTimezone => "timing.timezone",
            Self::EndsAt => "endsAt",
            Self::EndsAtAt => "endsAt.at",
            Self::Instruction => "instruction",
            Self::RunTimeoutSeconds => "runTimeoutSeconds",
            Self::OperationId => "operationId",
            Self::ScheduleId => "scheduleId",
            Self::RunId => "runId",
            Self::State => "state",
            Self::Creator => "creator",
            Self::Limit => "limit",
            Self::AfterScheduleId => "afterScheduleId",
            Self::AfterRunId => "afterRunId",
        }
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
    /// Central could not take the operation now; nothing changed. Retry a write with the same
    /// operation id, or send a read again.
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

    /// Whether `action` is a step this class allows. An operation whose outcome is partly
    /// saved or unknown is looked up before anything else: it is never retried blind and never
    /// called settled. Only a class that changed nothing for a passing reason is retried as is.
    #[must_use]
    pub fn allows_next_action(&self, action: ScheduleNextAction) -> bool {
        use ScheduleNextAction as Next;
        match (self, action) {
            (Self::InvalidRequest { .. }, Next::FixRequest)
            | (Self::NotFound {}, Next::FixRequest | Next::RefreshThenDecide)
            | (Self::NotPermitted {}, Next::AskOwner)
            | (Self::PreconditionFailed { .. }, Next::RefreshThenDecide | Next::NoneNeeded)
            | (Self::OperationConflict {}, Next::ChooseAnotherThread | Next::RefreshThenDecide)
            | (Self::BrieflyUnavailable {}, Next::RetrySameOperation | Next::RetryRequest)
            | (Self::PartlyApplied {} | Self::Uncertain {}, Next::RefreshThenDecide) => true,
            (
                Self::InvalidRequest { .. },
                Next::RefreshThenDecide
                | Next::RetrySameOperation
                | Next::RetryRequest
                | Next::ChooseAnotherThread
                | Next::AskOwner
                | Next::NoneNeeded,
            )
            | (
                Self::NotFound {},
                Next::RetrySameOperation
                | Next::RetryRequest
                | Next::ChooseAnotherThread
                | Next::AskOwner
                | Next::NoneNeeded,
            )
            | (
                Self::NotPermitted {},
                Next::FixRequest
                | Next::RefreshThenDecide
                | Next::RetrySameOperation
                | Next::RetryRequest
                | Next::ChooseAnotherThread
                | Next::NoneNeeded,
            )
            | (
                Self::PreconditionFailed { .. },
                Next::FixRequest
                | Next::RetrySameOperation
                | Next::RetryRequest
                | Next::ChooseAnotherThread
                | Next::AskOwner,
            )
            | (
                Self::OperationConflict {},
                Next::FixRequest
                | Next::RetrySameOperation
                | Next::RetryRequest
                | Next::AskOwner
                | Next::NoneNeeded,
            )
            | (
                Self::BrieflyUnavailable {},
                Next::FixRequest
                | Next::RefreshThenDecide
                | Next::ChooseAnotherThread
                | Next::AskOwner
                | Next::NoneNeeded,
            )
            | (
                Self::PartlyApplied {} | Self::Uncertain {},
                Next::FixRequest
                | Next::RetrySameOperation
                | Next::RetryRequest
                | Next::ChooseAnotherThread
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
    /// The error says to resend with the same operation id but names none: a read has none.
    #[error("the next action resends an operation id the error does not name")]
    NoOperationToRetry,
    /// The error says to resend a read, but names a write's operation id: a write is resent
    /// only with that id, so it is never applied twice.
    #[error("the next action resends a write without its operation id")]
    WriteNeedsItsOperationId,
}

impl NextActionMismatch {
    /// Whether `next_action` is a step the caller can take for an error of `class` that names
    /// `operation_id`: one the class allows, a resend with the same id only for a write that
    /// has one, and a plain resend only for a read.
    pub fn check(
        class: &ScheduleErrorClass,
        next_action: ScheduleNextAction,
        operation_id: Option<&OperationId>,
    ) -> Result<(), Self> {
        if !class.allows_next_action(next_action) {
            return Err(Self::ClassForbidsAction);
        }
        match (next_action, operation_id) {
            (ScheduleNextAction::RetrySameOperation, None) => Err(Self::NoOperationToRetry),
            (ScheduleNextAction::RetryRequest, Some(_)) => Err(Self::WriteNeedsItsOperationId),
            (ScheduleNextAction::RetrySameOperation, Some(_))
            | (ScheduleNextAction::RetryRequest, None)
            | (
                ScheduleNextAction::FixRequest
                | ScheduleNextAction::RefreshThenDecide
                | ScheduleNextAction::ChooseAnotherThread
                | ScheduleNextAction::AskOwner
                | ScheduleNextAction::NoneNeeded,
                Some(_) | None,
            ) => Ok(()),
        }
    }
}

/// Stable machine codes; their spelling never changes once released.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleErrorCode {
    RecipientSessionClosed,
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
    /// Send the same request again with the same operation id; only a write has one.
    RetrySameOperation,
    /// Send the same read again; a read records nothing and carries no operation id.
    RetryRequest,
    /// Target another session, or use the schedule that owns the thread.
    ChooseAnotherThread,
    /// Only the creator, the target session or the owner may do this.
    AskOwner,
    /// Nothing to do.
    NoneNeeded,
}

/// A failed schedule operation, closed and actionable. `whatChanged` is always the extent its
/// class states and `nextAction` a step its class allows: `retrySameOperation` only when it
/// names the operation id, `retryRequest` only for a read, which has none. A decoded or built
/// error that says otherwise is refused.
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
            schedule_id: fields.schedule_id,
            run_id: fields.run_id,
            operation_id: fields.operation_id,
            what_changed: fields.what_changed,
            next_action: fields.next_action,
        })
    }
}

impl ScheduleOperationError {
    /// The error for one operation, naming exactly the identities that operation carries; an
    /// error whose next action the caller could not take cannot be built.
    pub fn about(
        operation: &ScheduleOperation,
        code: ScheduleErrorCode,
        stage: ScheduleErrorStage,
        class: ScheduleErrorClass,
        next_action: ScheduleNextAction,
    ) -> Result<Self, NextActionMismatch> {
        NextActionMismatch::check(&class, next_action, operation.operation_id())?;
        Ok(Self {
            code,
            stage,
            what_changed: class.what_changed(),
            class,
            schedule_id: operation.schedule_id().cloned(),
            run_id: operation.run_id().cloned(),
            operation_id: operation.operation_id().cloned(),
            next_action,
        })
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
