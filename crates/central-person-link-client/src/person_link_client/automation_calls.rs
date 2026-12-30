//! Organization-owner commands on the authenticated person socket.
use super::{CallFailure, PersonCall, PersonLinkClient, PersonLinkError, PersonReply};
use crate::automation::{
    AutomationId, DeliveryId, OperationId, PersonRetiredWakesPage, SchedulePageLimit,
    ScheduleResult, WakePageLimit, WakeResult,
};
use central_link_protocol::person_link_rpc::{
    PersonListRetiredWakes, PersonListSchedules, PersonScheduleChange, PersonWakeDeliveryChange,
};

impl PersonLinkClient {
    pub async fn list_schedules(
        &self,
        after_schedule_id: Option<AutomationId>,
        limit: SchedulePageLimit,
    ) -> Result<ScheduleResult, PersonLinkError> {
        let reply = self
            .call(PersonCall::ListSchedules(PersonListSchedules {
                after_schedule_id,
                limit,
            }))
            .await
            .map_err(CallFailure::read_error)?;
        let PersonReply::Schedule(result) = reply else {
            return Err(PersonLinkError::Protocol);
        };
        Ok(*result)
    }

    pub async fn disable_schedule(
        &self,
        schedule_id: AutomationId,
        operation_id: Option<OperationId>,
    ) -> Result<ScheduleResult, PersonLinkError> {
        self.change_schedule(schedule_id, operation_id, PersonCall::DisableSchedule)
            .await
    }

    pub async fn enable_schedule(
        &self,
        schedule_id: AutomationId,
        operation_id: Option<OperationId>,
    ) -> Result<ScheduleResult, PersonLinkError> {
        self.change_schedule(schedule_id, operation_id, PersonCall::EnableSchedule)
            .await
    }

    async fn change_schedule(
        &self,
        schedule_id: AutomationId,
        operation_id: Option<OperationId>,
        call: fn(PersonScheduleChange) -> PersonCall,
    ) -> Result<ScheduleResult, PersonLinkError> {
        let operation_id = self.automation_operation_id(operation_id)?;
        let reply = self
            .call(call(PersonScheduleChange {
                schedule_id,
                operation_id: operation_id.clone(),
            }))
            .await;
        automation_outcome(operation_id, reply, |answer| match answer {
            PersonReply::Schedule(result) => Some(*result),
            _ => None,
        })
    }

    pub async fn list_retired_wakes(
        &self,
        after_delivery_id: Option<DeliveryId>,
        limit: WakePageLimit,
    ) -> Result<PersonRetiredWakesPage, PersonLinkError> {
        let reply = self
            .call(PersonCall::ListRetiredWakes(PersonListRetiredWakes {
                after_delivery_id,
                limit,
            }))
            .await
            .map_err(CallFailure::read_error)?;
        let PersonReply::RetiredWakes(page) = reply else {
            return Err(PersonLinkError::Protocol);
        };
        Ok(page)
    }

    pub async fn retry_wake_delivery(
        &self,
        delivery_id: DeliveryId,
        operation_id: Option<OperationId>,
    ) -> Result<WakeResult, PersonLinkError> {
        self.change_delivery(delivery_id, operation_id, PersonCall::RetryWakeDelivery)
            .await
    }

    pub async fn discard_wake_delivery(
        &self,
        delivery_id: DeliveryId,
        operation_id: Option<OperationId>,
    ) -> Result<WakeResult, PersonLinkError> {
        self.change_delivery(delivery_id, operation_id, PersonCall::DiscardWakeDelivery)
            .await
    }

    async fn change_delivery(
        &self,
        delivery_id: DeliveryId,
        operation_id: Option<OperationId>,
        call: fn(PersonWakeDeliveryChange) -> PersonCall,
    ) -> Result<WakeResult, PersonLinkError> {
        let operation_id = self.automation_operation_id(operation_id)?;
        let reply = self
            .call(call(PersonWakeDeliveryChange {
                delivery_id,
                operation_id: operation_id.clone(),
            }))
            .await;
        automation_outcome(operation_id, reply, |answer| match answer {
            PersonReply::WakeDelivery(result) => Some(*result),
            _ => None,
        })
    }

    fn automation_operation_id(
        &self,
        supplied: Option<OperationId>,
    ) -> Result<OperationId, PersonLinkError> {
        supplied.map_or_else(
            || {
                OperationId::try_from(crate::clock_uuid(self.clock.now().unix_millis()).to_string())
                    .map_err(|_| PersonLinkError::RequestId)
            },
            Ok,
        )
    }
}

fn automation_outcome<T>(
    operation_id: OperationId,
    reply: Result<PersonReply, CallFailure>,
    extract: impl FnOnce(PersonReply) -> Option<T>,
) -> Result<T, PersonLinkError> {
    match reply {
        Ok(answer) => extract(answer).ok_or(PersonLinkError::AutomationAnswerLost { operation_id }),
        Err(
            CallFailure::BeforeWrite(error)
            | CallFailure::AfterFirstWrite(error @ PersonLinkError::CallRefused(_)),
        ) => Err(error),
        Err(CallFailure::AfterFirstWrite(_) | CallFailure::AfterReplay(_)) => {
            Err(PersonLinkError::AutomationAnswerLost { operation_id })
        }
    }
}

#[cfg(test)]
#[path = "automation_calls_test.rs"]
mod tests;
