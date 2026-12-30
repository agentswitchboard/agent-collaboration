#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Maps the schedule machine's refusals to its closed command replies.

use central_storage::StoreFailure;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_model::s4b_schedule_wire::{
    ScheduleErrorClass as Class, ScheduleErrorCode as Code, ScheduleErrorStage as Stage,
    ScheduleFieldName, ScheduleLifecycleState, ScheduleNextAction as Action, ScheduleOperation,
    ScheduleOperationError, ScheduleResult,
};

use crate::ScheduleRefusal;

pub(crate) fn failure(
    operation: &ScheduleOperation,
    code: Code,
    stage: Stage,
    class: Class,
    action: Action,
) -> Result<ScheduleResult, StoreFailure> {
    ScheduleOperationError::about(operation, code, stage, class, action)
        .map(ScheduleResult::Failed)
        .map_err(|_| corrupt("schedule reply"))
}

pub(crate) fn not_found(
    operation: &ScheduleOperation,
    code: Code,
) -> Result<ScheduleResult, StoreFailure> {
    failure(
        operation,
        code,
        Stage::Authorization,
        Class::NotFound {},
        Action::FixRequest,
    )
}

pub(crate) fn finished(operation: &ScheduleOperation) -> Result<ScheduleResult, StoreFailure> {
    failure(
        operation,
        Code::ScheduleFinished,
        Stage::Lifecycle,
        Class::PreconditionFailed {
            current_state: ScheduleLifecycleState::Finished,
            required_state: ScheduleLifecycleState::Active,
        },
        Action::RefreshThenDecide,
    )
}

pub(crate) fn refusal(
    operation: &ScheduleOperation,
    refusal: ScheduleRefusal,
) -> Result<ScheduleResult, StoreFailure> {
    let (code, stage, class, action, holder) = match refusal {
        ScheduleRefusal::TimingViolation { field, .. } => (
            Code::InvalidTiming,
            Stage::Admission,
            invalid_field(&field)?,
            Action::FixRequest,
            None,
        ),
        ScheduleRefusal::TimeOutOfRange { field } => (
            Code::TimeOutOfRange,
            Stage::Admission,
            invalid_field(&field)?,
            Action::FixRequest,
            None,
        ),
        ScheduleRefusal::InvalidInput { field } => (
            Code::InvalidField,
            Stage::Admission,
            invalid_field(&field)?,
            Action::FixRequest,
            None,
        ),
        ScheduleRefusal::NoOccurrence {} => (
            Code::NoOccurrence,
            Stage::Admission,
            Class::InvalidRequest {
                field: ScheduleFieldName::Timing,
            },
            Action::FixRequest,
            None,
        ),
        ScheduleRefusal::ThreadOwnedBySchedule { schedule_id } => (
            Code::ThreadOwnedByAnotherSchedule,
            Stage::Admission,
            Class::OperationConflict {},
            Action::ChooseAnotherThread,
            Some(schedule_id),
        ),
        ScheduleRefusal::ThreadHasSchedule { schedule_id } => (
            Code::ThreadAlreadyScheduled,
            Stage::Admission,
            Class::OperationConflict {},
            Action::ChooseAnotherThread,
            Some(schedule_id),
        ),
        ScheduleRefusal::NotAuthorized {} => (
            Code::UnauthorizedActor,
            Stage::Authorization,
            Class::NotPermitted {},
            Action::AskOwner,
            None,
        ),
        ScheduleRefusal::InvalidIdentifier {} => return Err(StoreFailure::Unavailable),
    };
    let mut error = ScheduleOperationError::about(operation, code, stage, class, action)
        .map_err(|_| corrupt("schedule reply"))?;
    if holder.is_some() {
        error.schedule_id = holder;
    }
    Ok(ScheduleResult::Failed(error))
}

fn invalid_field(field: &str) -> Result<Class, StoreFailure> {
    let field = match field {
        "instruction" => ScheduleFieldName::Instruction,
        "timing" | "nextDueAt" | "anchorAt" | "createdAt" => ScheduleFieldName::Timing,
        "timing.at" => ScheduleFieldName::TimingAt,
        "timing.seconds" => ScheduleFieldName::TimingSeconds,
        "timing.expression" => ScheduleFieldName::TimingExpression,
        "timing.timezone" => ScheduleFieldName::TimingTimezone,
        "endsAt" => ScheduleFieldName::EndsAt,
        "endsAt.at" => ScheduleFieldName::EndsAtAt,
        "runTimeoutSeconds" => ScheduleFieldName::RunTimeoutSeconds,
        _ => return Err(corrupt("schedule refusal field")),
    };
    Ok(Class::InvalidRequest { field })
}
