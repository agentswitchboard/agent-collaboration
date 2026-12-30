//! Typed fixture replies for the connection machine's request and correlation checks.
use central_link_protocol::person_link_rpc::{
    PersonListSchedules, PersonScheduleChange, PersonWakeDeliveryChange,
};
use workspace_model::{
    s4a_wake_wire::{WakeAnswer, WakeCommandReply, WakeResult},
    s4b_schedule_wire::{
        ScheduleAnswer, ScheduleCommandReply, ScheduleErrorClass, ScheduleErrorCode,
        ScheduleErrorStage, ScheduleNextAction, ScheduleOperation, ScheduleOperationError,
        ScheduleResult,
    },
};

pub(super) fn schedule() -> PersonScheduleChange {
    PersonScheduleChange {
        operation_id: "019f0000-0000-7000-8000-00000000a001"
            .to_owned()
            .try_into()
            .unwrap(),
        schedule_id: "019f0000-0000-7000-8000-00000000a002".parse().unwrap(),
    }
}

pub(super) fn wake() -> PersonWakeDeliveryChange {
    PersonWakeDeliveryChange {
        operation_id: "019f0000-0000-7000-8000-00000000a003"
            .to_owned()
            .try_into()
            .unwrap(),
        delivery_id: "019f0000-0000-7000-8000-00000000a004"
            .to_owned()
            .try_into()
            .unwrap(),
    }
}

pub(super) fn schedules(request: &PersonListSchedules) -> ScheduleCommandReply {
    ScheduleCommandReply {
        subject: request.operation().subject(),
        result: ScheduleResult::Answered(ScheduleAnswer::Listed {
            limit: request.limit,
            after_schedule_id: request.after_schedule_id.clone(),
            schedules: vec![],
            next_after_schedule_id: None,
        }),
    }
}

pub(super) fn absent_schedule(operation: &ScheduleOperation) -> ScheduleCommandReply {
    ScheduleCommandReply {
        subject: operation.subject(),
        result: ScheduleResult::Failed(
            ScheduleOperationError::about(
                operation,
                ScheduleErrorCode::ScheduleNotFound,
                ScheduleErrorStage::Lifecycle,
                ScheduleErrorClass::NotFound {},
                ScheduleNextAction::RefreshThenDecide,
            )
            .unwrap(),
        ),
    }
}

pub(super) fn retried(request: &PersonWakeDeliveryChange) -> WakeCommandReply {
    WakeCommandReply {
        subject: request.retry().subject(),
        result: WakeResult::Answered(WakeAnswer::DeliveryRetryScheduled {
            operation_id: request.operation_id.clone(),
            delivery_id: request.delivery_id.clone(),
        }),
    }
}

pub(super) fn discarded(request: &PersonWakeDeliveryChange) -> WakeCommandReply {
    WakeCommandReply {
        subject: request.discard().subject(),
        result: WakeResult::Answered(WakeAnswer::RetiredDeliveryDiscarded {
            operation_id: request.operation_id.clone(),
            delivery_id: request.delivery_id.clone(),
        }),
    }
}
