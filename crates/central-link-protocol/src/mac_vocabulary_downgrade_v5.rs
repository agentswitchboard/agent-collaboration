//! Strip delivery causes and map internal faults before older Mac readers decode them.
use super::{
    CentralCallReply, DataFrame, TypedCallResult, WakeAnswer, WakeOperationStatus, WakeResult,
};
use workspace_model::s4b_schedule_wire::{MissedReason, ScheduleAnswer, ScheduleResult};

pub(super) fn adapt(frame: &DataFrame, vocabulary: u16) -> Option<DataFrame> {
    let DataFrame::CentralCallReply { result, .. } = frame else {
        return None;
    };
    let TypedCallResult::Answered {
        reply: CentralCallReply::WakeCommand(_) | CentralCallReply::ScheduleCommand(_),
    } = result.as_ref()
    else {
        return None;
    };
    let mut updated = frame.clone();
    let DataFrame::CentralCallReply { result, .. } = &mut updated else {
        return None;
    };
    if let TypedCallResult::Answered { reply } = result.as_mut() {
        if vocabulary < 5
            && let CentralCallReply::WakeCommand(envelope) = reply
            && let WakeResult::Answered(answer) = &mut envelope.body.result
        {
            strip_wake(answer);
        }
        if let CentralCallReply::ScheduleCommand(envelope) = reply
            && let ScheduleResult::Answered(answer) = &mut envelope.body.result
        {
            downgrade_schedule(answer, vocabulary);
        }
    }
    (&updated != frame).then_some(updated)
}

fn strip_wake(answer: &mut WakeAnswer) {
    match answer {
        WakeAnswer::Listed { wakes, .. } => {
            for wake in wakes {
                if let Some(d) = &mut wake.latest_delivery {
                    d.failure_reason = None;
                }
            }
        }
        WakeAnswer::Shown { wake, .. } => {
            if let Some(d) = &mut wake.latest_delivery {
                d.failure_reason = None;
            }
        }
        WakeAnswer::DeliveryShown { delivery } => delivery.failure_reason = None,
        WakeAnswer::DeliveriesListed { deliveries, .. } => {
            for d in deliveries {
                d.failure_reason = None;
            }
        }
        WakeAnswer::DeliveryReconciled(r) => {
            let _cleared = r.set_failure_reason(None);
        }
        WakeAnswer::OperationShown {
            status: WakeOperationStatus::Applied { answer },
            ..
        } => strip_wake(answer),
        WakeAnswer::OperationShown { .. }
        | WakeAnswer::Created { .. }
        | WakeAnswer::Cancelled { .. }
        | WakeAnswer::Paused { .. }
        | WakeAnswer::Resumed { .. }
        | WakeAnswer::Finished { .. }
        | WakeAnswer::DeliveryRetryScheduled { .. }
        | WakeAnswer::RetiredDeliveryDiscarded { .. }
        | WakeAnswer::DeliveryDiscarded { .. } => {}
    }
}

fn downgrade_schedule(answer: &mut ScheduleAnswer, vocabulary: u16) {
    let runs = match answer {
        ScheduleAnswer::RunsListed { runs, .. } => runs.as_mut_slice(),
        ScheduleAnswer::RunShown { run, .. } => std::slice::from_mut(run.as_mut()),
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
        | ScheduleAnswer::Enabled { .. } => return,
    };
    for run in runs {
        run.omit_session_details();
        if vocabulary < 7 && run.missed_reason() == Some(MissedReason::CentralBusy) {
            *run = run
                .clone()
                .map_missed_reason(|_| MissedReason::InternalFault);
        }
        if vocabulary < 5 && run.missed_reason() == Some(MissedReason::InternalFault) {
            *run = run.clone().map_missed_reason(|_| MissedReason::SessionBusy);
        }
    }
}
