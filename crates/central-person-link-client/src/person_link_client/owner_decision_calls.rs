use central_link_protocol::{
    LinkCallRefusal,
    owner_decision_rpc::{OwnerDecisionReply, OwnerDecisionRequest},
};
use workspace_ids::WorkLogEntryId;

use super::{CallFailure, PersonLinkClient};
use crate::{
    PersonLinkError,
    connection_machine::{PersonCall, PersonReply},
};

#[derive(Debug, Eq, PartialEq)]
pub enum OwnerDecisionOutcome {
    Reply(OwnerDecisionReply),
    Refused {
        reason: LinkCallRefusal,
    },
    /// The reserved work-log key remains the retry key after a lost answer.
    Unknown {
        entry_id: WorkLogEntryId,
        cause: PersonLinkError,
    },
}

impl PersonLinkClient {
    pub async fn owner_decision(
        &mut self,
        request: OwnerDecisionRequest,
    ) -> Result<OwnerDecisionOutcome, PersonLinkError> {
        let entry_id = request.entry_id().clone();
        let writes = matches!(request, OwnerDecisionRequest::Record { .. });
        let response = self.call(PersonCall::OwnerDecision(request)).await;
        match response {
            Ok(PersonReply::OwnerDecision(reply)) => Ok(OwnerDecisionOutcome::Reply(reply)),
            Ok(_) if writes => Ok(OwnerDecisionOutcome::Unknown {
                entry_id,
                cause: PersonLinkError::Protocol,
            }),
            Ok(_) => Err(PersonLinkError::Protocol),
            Err(CallFailure::AfterFirstWrite(PersonLinkError::CallRefused(reason))) => {
                Ok(OwnerDecisionOutcome::Refused { reason })
            }
            Err(CallFailure::AfterReplay(PersonLinkError::CallRefused(reason))) if writes => {
                Ok(OwnerDecisionOutcome::Unknown {
                    entry_id,
                    cause: PersonLinkError::ReplayRefused(reason),
                })
            }
            Err(CallFailure::AfterFirstWrite(cause) | CallFailure::AfterReplay(cause))
                if writes =>
            {
                Ok(OwnerDecisionOutcome::Unknown { entry_id, cause })
            }
            Err(failure) => Err(failure.read_error()),
        }
    }
}
