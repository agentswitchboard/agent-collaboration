//! Engine inspection and idempotent repair over the person's connection.
use super::{Answered, CallFailure, PersonLinkClient, WriteProgress};
use crate::{
    PersonLinkError,
    connection_machine::{PersonCall, PersonReply},
};
use central_link_protocol::person_link_rpc::{
    OrganizationEngineRepairRefusal as Refusal, OrganizationEngineRepairReply as Reply,
    OrganizationEngineRepairRequest as Request, PersonEngineRetiredPageLimit,
};
use uuid::Uuid;
use workspace_ids::RequestId;

impl PersonLinkClient {
    pub async fn engine_health(&mut self) -> Result<Reply, PersonLinkError> {
        self.engine_read(Request::Health {}).await
    }
    pub async fn engine_retired(
        &mut self,
        after: Option<Uuid>,
        limit: PersonEngineRetiredPageLimit,
    ) -> Result<Reply, PersonLinkError> {
        self.engine_read(Request::ListRetired { after, limit })
            .await
    }
    async fn engine_read(&self, request: Request) -> Result<Reply, PersonLinkError> {
        let reply = self
            .call(PersonCall::EngineRepair(request))
            .await
            .map_err(CallFailure::read_error)?;
        let PersonReply::EngineRepair(answer) = reply else {
            return Err(PersonLinkError::Protocol);
        };
        Ok(answer)
    }

    pub async fn engine_retry(
        &mut self,
        attempt_id: Uuid,
        operation_id: Option<RequestId>,
    ) -> Result<Reply, PersonLinkError> {
        let operation_id = self.write_id(operation_id)?;
        let reply = self
            .call_with_progress(PersonCall::EngineRepair(Request::Retry {
                operation_id: operation_id.clone(),
                attempt_id,
            }))
            .await;
        repair_outcome(operation_id, reply)
    }

    pub async fn engine_discard(
        &mut self,
        attempt_id: Uuid,
        operation_id: Option<RequestId>,
    ) -> Result<Reply, PersonLinkError> {
        let operation_id = self.write_id(operation_id)?;
        let reply = self
            .call_with_progress(PersonCall::EngineRepair(Request::Discard {
                operation_id: operation_id.clone(),
                attempt_id,
            }))
            .await;
        repair_outcome(operation_id, reply)
    }
}

// A replay can lose authority before Central can establish the first write's outcome.
// A domain refusal answers the operation under its original ID.
fn repair_outcome(
    operation_id: RequestId,
    reply: Result<Answered, CallFailure>,
) -> Result<Reply, PersonLinkError> {
    match reply {
        Ok(Answered {
            reply:
                PersonReply::EngineRepair(Reply::Refused {
                    reason: Refusal::NotPermitted {} | Refusal::SecondFactorRequired { .. },
                }),
            write_progress: WriteProgress::Replay,
        }) => Err(PersonLinkError::EngineRepairAnswerLost { operation_id }),
        Ok(Answered {
            reply:
                PersonReply::EngineRepair(
                    answer @ (Reply::Retried {} | Reply::Discarded {} | Reply::Refused { .. }),
                ),
            ..
        }) => Ok(answer),
        Err(CallFailure::AfterFirstWrite(error @ PersonLinkError::CallRefused(_))) => Err(error),
        Err(failure @ CallFailure::BeforeWrite(_)) => Err(failure.read_error()),
        Ok(_) | Err(CallFailure::AfterFirstWrite(_) | CallFailure::AfterReplay(_)) => {
            Err(PersonLinkError::EngineRepairAnswerLost { operation_id })
        }
    }
}

#[cfg(test)]
#[path = "engine_calls_test.rs"]
mod tests;
