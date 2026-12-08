//! Approval-gated full access (`initiative/D119`, owner decision P1). Before a
//! full-access create launches or a running session moves into full access,
//! the Host uses the Mac owner's approved `session_full_access` once at
//! Central for exactly that target. Anything but `Consumed` refuses the change
//! before the provider is touched.
use central_link_protocol::person_link_rpc::{FullAccessTargetText, SessionFullAccessTarget};
use central_link_protocol::session_action_approval_rpc::{
    SessionActionApprovalOp, SessionActionApprovalRefusal, SessionActionApprovalReply,
    SessionActionApprovalRpc,
};
use router_clock::ClockInstant;
use switchboard_message_system::{CentralWorkOutcome, CentralWorkPort};
use workspace_ids::{CentralSessionId, RequestId, SessionApprovalId, SessionId, WorkspaceId};

/// Why a full-access approval could not be used; the change did not happen.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum FullAccessApprovalRefusal {
    #[error("the full-access target names a value Central cannot carry")]
    InvalidTarget,
    #[error("this Mac has no registered link to Central; full access needs Central's approval")]
    CentralUnavailable,
    #[error("Central refused the full-access approval: {0:?}")]
    Refused(SessionActionApprovalRefusal),
    #[error("Central did not confirm the full-access approval")]
    NotConfirmed,
}

/// The create or elevation one full-access approval must name.
pub enum FullAccessRequest<'request> {
    Create {
        endpoint_id: &'request str,
        operation_id: &'request str,
        mode: &'request str,
    },
    Elevate {
        central_session_id: &'request CentralSessionId,
        agent_session_id: &'request SessionId,
        mode: &'request str,
    },
}

fn label(value: &str) -> Result<FullAccessTargetText, FullAccessApprovalRefusal> {
    FullAccessTargetText::try_from(value.to_owned())
        .map_err(|_| FullAccessApprovalRefusal::InvalidTarget)
}

impl FullAccessRequest<'_> {
    /// The exact target an approval for this create or elevation names.
    pub(crate) fn target(&self) -> Result<SessionFullAccessTarget, FullAccessApprovalRefusal> {
        Ok(match self {
            Self::Create {
                endpoint_id,
                operation_id,
                mode,
            } => SessionFullAccessTarget::CreateSession {
                endpoint_id: label(endpoint_id)?,
                operation_id: label(operation_id)?,
                mode: label(mode)?,
            },
            Self::Elevate {
                central_session_id,
                agent_session_id,
                mode,
            } => SessionFullAccessTarget::ElevateSession {
                central_session_id: (*central_session_id).clone(),
                agent_session_id: (*agent_session_id).clone(),
                mode: label(mode)?,
            },
        })
    }
}

/// Use the approved full-access approval once at Central for `request`,
/// executing in `workspace_id`, over the registered work link `calls` holds,
/// answering by `deadline`.
pub(crate) async fn consume_full_access(
    calls: &CentralWorkPort,
    deadline: ClockInstant,
    approval_id: &SessionApprovalId,
    workspace_id: &WorkspaceId,
    request: FullAccessRequest<'_>,
) -> Result<(), FullAccessApprovalRefusal> {
    let target = request.target()?;
    let link = calls
        .registered_link()
        .map_err(|_| FullAccessApprovalRefusal::CentralUnavailable)?;
    let operation_id = RequestId::try_from(uuid::Uuid::now_v7().to_string())
        .map_err(|_| FullAccessApprovalRefusal::InvalidTarget)?;
    match calls
        .call_on::<SessionActionApprovalRpc>(
            &link,
            link.enrollment().organization_id.clone(),
            SessionActionApprovalOp::ConsumeSessionFullAccess {
                operation_id,
                approval_id: approval_id.clone(),
                workspace_id: workspace_id.clone(),
                target,
            },
            deadline,
        )
        .await
    {
        CentralWorkOutcome::Answered(SessionActionApprovalReply::Consumed {
            approval_id: used,
            ..
        }) if &used == approval_id => Ok(()),
        CentralWorkOutcome::Answered(SessionActionApprovalReply::Refused { reason }) => {
            Err(FullAccessApprovalRefusal::Refused(reason))
        }
        CentralWorkOutcome::Answered(_) | CentralWorkOutcome::RefusedByCentral(_) => {
            Err(FullAccessApprovalRefusal::NotConfirmed)
        }
        // An answer that may have used it still allows nothing here.
        CentralWorkOutcome::AnswerLost(_)
        | CentralWorkOutcome::RefusedByLink(_)
        | CentralWorkOutcome::NotReached(_) => Err(FullAccessApprovalRefusal::CentralUnavailable),
    }
}
