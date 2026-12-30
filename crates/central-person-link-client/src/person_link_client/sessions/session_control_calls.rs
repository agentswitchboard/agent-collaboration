//! Reconcile a lost control reply through the person's session list.
use super::{CallFailure, PersonCall, PersonLinkClient, PersonLinkError, PersonReply};
use central_link_protocol::person_link_rpc::{PersonSessionControlReply, PersonSessionTarget};

impl PersonLinkClient {
    pub async fn close_session(
        &self,
        target: PersonSessionTarget,
    ) -> Result<PersonSessionControlReply, PersonLinkError> {
        self.control_session(target, PersonCall::CloseSession).await
    }

    pub async fn reopen_session(
        &self,
        target: PersonSessionTarget,
    ) -> Result<PersonSessionControlReply, PersonLinkError> {
        self.control_session(target, PersonCall::ReopenSession)
            .await
    }

    async fn control_session(
        &self,
        target: PersonSessionTarget,
        call: fn(PersonSessionTarget) -> PersonCall,
    ) -> Result<PersonSessionControlReply, PersonLinkError> {
        let session_id = target.central_session_id.clone();
        match self.call(call(target)).await {
            Ok(PersonReply::SessionControl(reply)) => Ok(reply),
            Err(
                CallFailure::BeforeWrite(error)
                | CallFailure::AfterFirstWrite(error @ PersonLinkError::CallRefused(_)),
            ) => Err(error),
            Ok(_) | Err(CallFailure::AfterFirstWrite(_) | CallFailure::AfterReplay(_)) => {
                Err(PersonLinkError::SessionControlAnswerLost { session_id })
            }
        }
    }
}
