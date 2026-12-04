//! Translate Workspace operation results without consulting the request runtime.

use central_storage::{BatchOutcome, StoreFailure};
use workspace_model::{WorkspaceReply, WorkspaceResult};

pub(crate) fn reply(result: WorkspaceResult) -> WorkspaceReply {
    WorkspaceReply {
        result,
        actors: vec![],
    }
}

pub(crate) fn store_result(
    result: Result<BatchOutcome, StoreFailure>,
) -> Result<Option<WorkspaceResult>, StoreFailure> {
    match result {
        Ok(BatchOutcome::Applied { .. }) => Ok(None),
        Ok(BatchOutcome::GuardFailed { .. } | BatchOutcome::ConstraintViolated { .. }) => {
            Ok(Some(WorkspaceResult::Conflict))
        }
        Err(StoreFailure::AnswerLost) => Ok(Some(WorkspaceResult::OutcomeUnknown)),
        Err(StoreFailure::Unavailable) | Ok(BatchOutcome::StatementRejected { .. }) => {
            Ok(Some(WorkspaceResult::CentralUnavailable))
        }
        Err(error @ (StoreFailure::Corrupt { .. } | StoreFailure::AlarmUnpublishable { .. })) => {
            Err(error)
        }
    }
}
