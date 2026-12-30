#![deny(clippy::wildcard_enum_match_arm)]
use workspace_model::s4b_schedule_wire::{
    MissedReason, ScheduleAnswer, ScheduleErrorCode, ScheduleOperationError, ScheduleResult,
};
pub(super) fn downgrade_schedule_result_v0(result: &ScheduleResult) -> Option<ScheduleResult> {
    match result {
        ScheduleResult::Failed(error) => {
            downgrade_schedule_error_v0(error).map(ScheduleResult::Failed)
        }
        ScheduleResult::Answered(answer) => {
            downgrade_schedule_answer_v0(answer).map(ScheduleResult::Answered)
        }
    }
}

fn downgrade_schedule_error_v0(error: &ScheduleOperationError) -> Option<ScheduleOperationError> {
    let code = downgrade_schedule_error_code_v0(error.code)?;
    let mut updated = error.clone();
    updated.code = code;
    Some(updated)
}

fn downgrade_schedule_error_code_v0(code: ScheduleErrorCode) -> Option<ScheduleErrorCode> {
    match code {
        ScheduleErrorCode::RecipientSessionClosed => Some(ScheduleErrorCode::InvalidField),
        ScheduleErrorCode::InvalidField
        | ScheduleErrorCode::InvalidTiming
        | ScheduleErrorCode::TimeOutOfRange
        | ScheduleErrorCode::NoOccurrence
        | ScheduleErrorCode::ThreadOwnedByAnotherSchedule
        | ScheduleErrorCode::ThreadAlreadyScheduled
        | ScheduleErrorCode::UnauthorizedActor
        | ScheduleErrorCode::ScheduleNotFound
        | ScheduleErrorCode::RunNotFound
        | ScheduleErrorCode::ScheduleFinished
        | ScheduleErrorCode::OperationIdReused
        | ScheduleErrorCode::CentralUnavailable
        | ScheduleErrorCode::PartlyApplied
        | ScheduleErrorCode::OutcomeUnknown => None,
    }
}

fn downgrade_schedule_answer_v0(answer: &ScheduleAnswer) -> Option<ScheduleAnswer> {
    match answer {
        ScheduleAnswer::RunsListed {
            limit,
            after_run_id,
            runs,
            next_after_run_id,
        } => {
            let needs_downgrade = runs.iter().any(|run| {
                run.missed_reason()
                    .and_then(downgrade_missed_reason_v0)
                    .is_some()
            });
            if !needs_downgrade {
                return None;
            }
            let runs = runs
                .iter()
                .cloned()
                .map(|run| {
                    run.map_missed_reason(|reason| {
                        downgrade_missed_reason_v0(reason).unwrap_or(reason)
                    })
                })
                .collect();
            Some(ScheduleAnswer::RunsListed {
                limit: *limit,
                after_run_id: after_run_id.clone(),
                runs,
                next_after_run_id: next_after_run_id.clone(),
            })
        }
        ScheduleAnswer::RunShown {
            run,
            frozen_instruction,
        } => {
            let downgraded = downgrade_missed_reason_v0(run.missed_reason()?)?;
            Some(ScheduleAnswer::RunShown {
                run: Box::new(run.as_ref().clone().map_missed_reason(|_| downgraded)),
                frozen_instruction: frozen_instruction.clone(),
            })
        }
        ScheduleAnswer::Created { .. }
        | ScheduleAnswer::Listed { .. }
        | ScheduleAnswer::Shown { .. }
        | ScheduleAnswer::InstructionUpdated { .. }
        | ScheduleAnswer::InstructionCreated { .. }
        | ScheduleAnswer::InstructionRevised { .. }
        | ScheduleAnswer::InstructionShown { .. }
        | ScheduleAnswer::InstructionsListed { .. }
        | ScheduleAnswer::RevisionsListed { .. }
        | ScheduleAnswer::Exported { .. }
        | ScheduleAnswer::Imported { .. }
        | ScheduleAnswer::TimingUpdated { .. }
        | ScheduleAnswer::TimeoutUpdated { .. }
        | ScheduleAnswer::Disabled { .. }
        | ScheduleAnswer::Enabled { .. } => None,
    }
}

fn downgrade_missed_reason_v0(reason: MissedReason) -> Option<MissedReason> {
    match reason {
        MissedReason::SessionClosed => Some(MissedReason::SessionGone),
        MissedReason::CentralBusy
        | MissedReason::MacOffline
        | MissedReason::InternalFault
        | MissedReason::SessionBusy
        | MissedReason::SessionBlocked
        | MissedReason::SessionGone
        | MissedReason::PreviousRunStillRunning
        | MissedReason::RetryWindowExpired => None,
    }
}
