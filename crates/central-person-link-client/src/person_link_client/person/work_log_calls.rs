//! Deleting a work-log entry's text requires a person and the caller's explicit confirmation.
use super::{CallFailure, PersonCall, PersonLinkClient, PersonLinkError, PersonReply};
use crate::work_log::{PersonDeleteWorkLogText, PersonDeleteWorkLogTextReply};

impl PersonLinkClient {
    pub async fn delete_work_log_text(
        &self,
        request: PersonDeleteWorkLogText,
    ) -> Result<PersonDeleteWorkLogTextReply, PersonLinkError> {
        let workspace_id = request.workspace_id.clone();
        let entry_id = request.entry_id.clone();
        match self.call(PersonCall::DeleteWorkLogText(request)).await {
            Ok(PersonReply::WorkLogDeletion(reply)) => Ok(reply),
            Err(
                CallFailure::BeforeWrite(cause)
                | CallFailure::AfterFirstWrite(cause @ PersonLinkError::CallRefused(_)),
            ) => Err(cause),
            Ok(_) | Err(CallFailure::AfterFirstWrite(_) | CallFailure::AfterReplay(_)) => {
                Err(PersonLinkError::WorkLogDeletionAnswerLost {
                    workspace_id,
                    entry_id,
                })
            }
        }
    }
}
