//! The person link's workspace membership calls (`workspace-collaboration/DEL-04`).
//!
//! `ListMembers` retries normally and surfaces read errors. Every write carries a caller- or
//! CLI-minted `operation_id` and preserves write progress: once the first write has been sent,
//! an unanswered disconnect, a link refusal of a reconnect replay, or a live-authority refusal
//! answering only the replay returns [`WorkspaceMembershipOutcome::PossiblyApplied`] with the
//! original `operation_id`. Central checks live authority before any retained answer
//! (`data-and-access-spec` DA-R7), so such a refusal says nothing about the first attempt.
use central_link_protocol::{
    LinkCallRefusal,
    person_link_rpc::{
        WorkspaceMembershipRefusal, WorkspaceMembershipReply, WorkspaceMembershipRequest,
    },
};
use workspace_ids::RequestId;

use super::{Answered, CallFailure, PersonLinkClient, WriteProgress};
use crate::{
    PersonLinkError,
    connection_machine::{PersonCall, PersonReply},
};

/// Result of one workspace membership call on the person link.
#[derive(Debug, Eq, PartialEq)]
pub enum WorkspaceMembershipOutcome {
    /// Central answered the call definitively, or with its retained answer to an exact retry.
    Reply(WorkspaceMembershipReply),
    /// Central refused the first and only attempt at the link layer; nothing changed.
    Refused { reason: LinkCallRefusal },
    /// A write reached the socket and its first attempt has no definitive answer. Central may
    /// already have applied it; retry with the same `operation_id`.
    PossiblyApplied {
        operation_id: RequestId,
        cause: PersonLinkError,
    },
}

impl PersonLinkClient {
    /// Execute one workspace membership read or write over the person link.
    pub async fn workspace_membership(
        &mut self,
        request: WorkspaceMembershipRequest,
    ) -> Result<WorkspaceMembershipOutcome, PersonLinkError> {
        let Some(operation_id) = write_operation_id(&request) else {
            let reply = self
                .call(PersonCall::WorkspaceMembership(request))
                .await
                .map_err(CallFailure::read_error)?;
            let PersonReply::WorkspaceMembership(reply) = reply else {
                return Err(PersonLinkError::Protocol);
            };
            return Ok(WorkspaceMembershipOutcome::Reply(*reply));
        };
        let answered = self
            .call_with_progress(PersonCall::WorkspaceMembership(request))
            .await;
        membership_write_outcome(operation_id, answered)
    }
}

/// The `operation_id` of a write; `None` for the `ListMembers` read.
#[must_use]
pub fn write_operation_id(request: &WorkspaceMembershipRequest) -> Option<RequestId> {
    match request {
        WorkspaceMembershipRequest::AddMember { operation_id, .. }
        | WorkspaceMembershipRequest::UpdateMemberRole { operation_id, .. }
        | WorkspaceMembershipRequest::RemoveMember { operation_id, .. }
        | WorkspaceMembershipRequest::LeaveWorkspace { operation_id, .. }
        | WorkspaceMembershipRequest::JoinWorkspaceAsOwner { operation_id, .. } => {
            Some(operation_id.clone())
        }
        WorkspaceMembershipRequest::ListMembers { .. } => None,
    }
}

/// A refusal of the caller's live authority, which Central answers before any retained reply.
const fn refuses_live_authority(refusal: &WorkspaceMembershipRefusal) -> bool {
    match refusal {
        WorkspaceMembershipRefusal::NotPermitted {}
        | WorkspaceMembershipRefusal::SecondFactorRequired { .. }
        | WorkspaceMembershipRefusal::NotMember {}
        | WorkspaceMembershipRefusal::NotWorkspaceManager {} => true,
        WorkspaceMembershipRefusal::WorkspaceNotFound {}
        | WorkspaceMembershipRefusal::WorkspaceArchived {}
        | WorkspaceMembershipRefusal::LastWorkspaceManager {}
        | WorkspaceMembershipRefusal::TargetPersonInactive {}
        | WorkspaceMembershipRefusal::TargetNotMember {}
        | WorkspaceMembershipRefusal::AlreadyMember {}
        | WorkspaceMembershipRefusal::InvalidCursor {}
        | WorkspaceMembershipRefusal::OperationConflict {} => false,
    }
}

fn membership_write_outcome(
    operation_id: RequestId,
    reply: Result<Answered, CallFailure>,
) -> Result<WorkspaceMembershipOutcome, PersonLinkError> {
    match reply {
        Ok(Answered {
            reply: PersonReply::WorkspaceMembership(reply),
            write_progress: WriteProgress::Replay,
        }) if matches!(
            &*reply,
            WorkspaceMembershipReply::Refused { reason } if refuses_live_authority(reason)
        ) =>
        {
            Ok(WorkspaceMembershipOutcome::PossiblyApplied {
                operation_id,
                cause: PersonLinkError::ReplayRefused(LinkCallRefusal::NotPermitted),
            })
        }
        Ok(Answered {
            reply: PersonReply::WorkspaceMembership(reply),
            ..
        }) => Ok(WorkspaceMembershipOutcome::Reply(*reply)),
        Ok(_) => Ok(WorkspaceMembershipOutcome::PossiblyApplied {
            operation_id,
            cause: PersonLinkError::Protocol,
        }),
        Err(failure @ CallFailure::BeforeWrite(_)) => Err(failure.read_error()),
        // Central answered the only attempt with a link refusal, so nothing changed.
        Err(CallFailure::AfterFirstWrite(PersonLinkError::CallRefused(reason))) => {
            Ok(WorkspaceMembershipOutcome::Refused { reason })
        }
        // A refusal on a replay answers only the replay; the prior attempt may have committed.
        Err(CallFailure::AfterReplay(PersonLinkError::CallRefused(reason))) => {
            Ok(WorkspaceMembershipOutcome::PossiblyApplied {
                operation_id,
                cause: PersonLinkError::ReplayRefused(reason),
            })
        }
        Err(CallFailure::AfterFirstWrite(cause) | CallFailure::AfterReplay(cause)) => {
            Ok(WorkspaceMembershipOutcome::PossiblyApplied {
                operation_id,
                cause,
            })
        }
    }
}

#[cfg(test)]
#[path = "membership_calls_test.rs"]
mod tests;
