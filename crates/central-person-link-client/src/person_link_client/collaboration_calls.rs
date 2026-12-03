//! The person link's bilateral workspace-collaboration and shared-thread calls.
//!
//! Read operations (`List`, `ListSharedThreads`) retry normally and surface read errors.
//! Mutating operations carry a caller- or CLI-minted `request_id` and preserve write progress:
//! once the first write has been sent to the socket, any unanswered disconnect or refusal of a
//! reconnect replay returns [`WorkspaceCollaborationOutcome::PossiblyApplied`] carrying the
//! original `request_id` so the caller can safely retry without losing idempotency certainty.
use central_link_protocol::{
    LinkCallRefusal,
    person_link_rpc::{
        WorkspaceCollaborationOperation, WorkspaceCollaborationRefusal,
        WorkspaceCollaborationResult,
    },
};
use workspace_ids::RequestId;

use super::{Answered, CallFailure, PersonLinkClient, WriteProgress};
use crate::{
    PersonLinkError,
    connection_machine::{PersonCall, PersonReply},
};

/// Result of one bilateral workspace-collaboration or shared-thread call on the person link.
#[derive(Debug, Eq, PartialEq)]
pub enum WorkspaceCollaborationOutcome {
    /// Central answered the call definitively (or returned an authoritative replay from its
    /// idempotency ledger).
    Reply(WorkspaceCollaborationResult),
    /// Central explicitly refused the first (and only) attempt at the link layer; nothing changed.
    Refused { reason: LinkCallRefusal },
    /// A mutating call was written to the socket and no definitive answer returned for that first
    /// attempt. Central may already have applied it; retry with the same `request_id`.
    PossiblyApplied {
        request_id: RequestId,
        cause: PersonLinkError,
    },
}

impl PersonLinkClient {
    /// Execute a workspace-collaboration read or mutation over the person link.
    pub async fn workspace_collaboration(
        &mut self,
        operation: WorkspaceCollaborationOperation,
    ) -> Result<WorkspaceCollaborationOutcome, PersonLinkError> {
        let Some(request_id) = mutation_request_id(&operation) else {
            let reply = self
                .call(PersonCall::WorkspaceCollaboration(operation))
                .await
                .map_err(CallFailure::read_error)?;
            let PersonReply::WorkspaceCollaboration(result) = reply else {
                return Err(PersonLinkError::Protocol);
            };
            return Ok(WorkspaceCollaborationOutcome::Reply(*result));
        };

        let answered = self
            .call_with_progress(PersonCall::WorkspaceCollaboration(operation))
            .await;
        collaboration_mutation_outcome(request_id, answered)
    }
}

fn mutation_request_id(operation: &WorkspaceCollaborationOperation) -> Option<RequestId> {
    match operation {
        WorkspaceCollaborationOperation::Propose { request_id, .. }
        | WorkspaceCollaborationOperation::Accept { request_id, .. }
        | WorkspaceCollaborationOperation::Revoke { request_id, .. }
        | WorkspaceCollaborationOperation::InviteWorkspaceToThread { request_id, .. }
        | WorkspaceCollaborationOperation::RevokeSharedThreadInvitation { request_id, .. } => {
            Some(request_id.clone())
        }
        WorkspaceCollaborationOperation::List { .. }
        | WorkspaceCollaborationOperation::ListSharedThreads { .. } => None,
    }
}

fn collaboration_mutation_outcome(
    request_id: RequestId,
    reply: Result<Answered, CallFailure>,
) -> Result<WorkspaceCollaborationOutcome, PersonLinkError> {
    match reply {
        Ok(Answered {
            reply: PersonReply::WorkspaceCollaboration(result),
            write_progress: WriteProgress::Replay,
        }) if matches!(
            *result,
            WorkspaceCollaborationResult::Refused {
                refusal: WorkspaceCollaborationRefusal::PersonCallerRequired {}
                    | WorkspaceCollaborationRefusal::WorkspaceAuthorityDenied { .. }
            }
        ) =>
        {
            Ok(WorkspaceCollaborationOutcome::PossiblyApplied {
                request_id,
                cause: PersonLinkError::ReplayRefused(LinkCallRefusal::NotPermitted),
            })
        }
        Ok(Answered {
            reply: PersonReply::WorkspaceCollaboration(result),
            ..
        }) => Ok(WorkspaceCollaborationOutcome::Reply(*result)),
        Ok(_) => Ok(WorkspaceCollaborationOutcome::PossiblyApplied {
            request_id,
            cause: PersonLinkError::Protocol,
        }),
        Err(failure @ CallFailure::BeforeWrite(_)) => Err(failure.read_error()),
        // Central answered the only attempt with a link refusal, so nothing changed.
        Err(CallFailure::AfterFirstWrite(PersonLinkError::CallRefused(reason))) => {
            Ok(WorkspaceCollaborationOutcome::Refused { reason })
        }
        // A refusal on a replay answers only the replay; the prior attempt may have committed.
        Err(CallFailure::AfterReplay(PersonLinkError::CallRefused(reason))) => {
            Ok(WorkspaceCollaborationOutcome::PossiblyApplied {
                request_id,
                cause: PersonLinkError::ReplayRefused(reason),
            })
        }
        Err(CallFailure::AfterFirstWrite(cause) | CallFailure::AfterReplay(cause)) => {
            Ok(WorkspaceCollaborationOutcome::PossiblyApplied { request_id, cause })
        }
    }
}

#[cfg(test)]
#[path = "collaboration_calls_test.rs"]
mod tests;
