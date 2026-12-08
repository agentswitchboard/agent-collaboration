//! The Mac's own reads and requests of its owner's session approvals
//! (`initiative/D119`, P1; D118 and D122): raise a `session_full_access`
//! approval for one exact create or elevation, and read any of this Mac's
//! approvals as it stands now, so `codex-router session` can show the owner's
//! Switchboard link and wait for the decision. Central answers; the Mac only
//! reports, and nothing here uses an approval.
use central_link_protocol::person_link_rpc::{JoinNote, JoinRequestState};
use central_link_protocol::person_link_rpc::{SessionActionApprovalRecord, SessionApprovalKind};
use central_link_protocol::session_action_approval_rpc::{
    SessionActionApprovalOp, SessionActionApprovalRefusal, SessionActionApprovalReply,
    SessionActionApprovalRpc,
};
use router_clock::ClockInstant;
use switchboard_message_system::{CentralWorkOutcome, CentralWorkPort};
use workspace_ids::{CentralSessionId, RequestId, SessionApprovalId, WorkspaceId};

use crate::full_access_approval::{FullAccessApprovalRefusal, FullAccessRequest};

/// Where one session approval stands, as the Mac reports it.
#[derive(Clone, Copy, Debug, serde::Deserialize, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionApprovalStanding {
    /// Waiting for the Mac owner.
    Pending,
    /// Approved and not yet used.
    Approved,
    /// Approved and used once; it never works again.
    Used,
    Declined,
    Withdrawn,
    Expired,
    Superseded,
}

impl SessionApprovalStanding {
    /// Whether the owner's decision, or the approval's end, is settled.
    #[must_use]
    pub const fn is_settled(self) -> bool {
        !matches!(self, Self::Pending)
    }
}

/// Which action a session approval allows.
#[derive(Clone, Copy, Debug, serde::Deserialize, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionApprovalAction {
    SessionAdmission,
    SessionFullAccess,
}

/// One of this Mac's session approvals, as `codex-router session` reports it
/// over the operator socket and in `--json`.
#[derive(Clone, Debug, serde::Deserialize, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionApprovalSummary {
    pub approval_id: String,
    pub action: SessionApprovalAction,
    pub standing: SessionApprovalStanding,
    pub workspace_id: String,
    pub expires_at: String,
}

impl From<&SessionActionApprovalRecord> for SessionApprovalSummary {
    fn from(record: &SessionActionApprovalRecord) -> Self {
        let standing = match (record.state, record.consumed_at) {
            (JoinRequestState::Pending, _) => SessionApprovalStanding::Pending,
            (JoinRequestState::Approved, None) => SessionApprovalStanding::Approved,
            (JoinRequestState::Approved, Some(_)) => SessionApprovalStanding::Used,
            (JoinRequestState::Declined, _) => SessionApprovalStanding::Declined,
            (JoinRequestState::Withdrawn, _) => SessionApprovalStanding::Withdrawn,
            (JoinRequestState::Expired, _) => SessionApprovalStanding::Expired,
            (JoinRequestState::Superseded, _) => SessionApprovalStanding::Superseded,
        };
        Self {
            approval_id: record.approval_id.as_str().to_owned(),
            action: match record.subject.kind() {
                SessionApprovalKind::SessionAdmission => SessionApprovalAction::SessionAdmission,
                SessionApprovalKind::SessionFullAccess => SessionApprovalAction::SessionFullAccess,
            },
            standing,
            workspace_id: record.workspace_id.as_str().to_owned(),
            expires_at: record
                .expires_at
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        }
    }
}

/// Why Central could not raise or read a session approval for this Mac.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SessionApprovalCallRefusal {
    #[error("{0} is not a valid approval id")]
    InvalidApprovalId(String),
    #[error("{0} is not a valid workspace id")]
    InvalidWorkspaceId(String),
    #[error("{0} is not a valid Central session id")]
    InvalidCentralSessionId(String),
    #[error("the note is not a valid approval note")]
    InvalidNote,
    #[error(transparent)]
    FullAccess(#[from] FullAccessApprovalRefusal),
    #[error("Central refused: {0:?}")]
    Refused(SessionActionApprovalRefusal),
    #[error("Central answered with another approval than the one asked about")]
    Mismatched,
}

/// The full-access create or elevation the operator asks the owner to allow.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FullAccessApprovalInput {
    pub workspace_id: String,
    pub target: FullAccessTargetInput,
    pub note: Option<String>,
}

/// The exact target, before validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FullAccessTargetInput {
    /// A new session the Router will start in `mode` under `endpoint_id`, as
    /// the create named `operation_id`.
    Create {
        endpoint_id: String,
        operation_id: String,
        mode: String,
    },
    /// The running registered session `central_session_id` (chat
    /// `agent_session_id`) moving into `mode`.
    Elevate {
        central_session_id: String,
        agent_session_id: String,
        mode: String,
    },
}

fn operation_id() -> Result<RequestId, FullAccessApprovalRefusal> {
    RequestId::try_from(uuid::Uuid::now_v7().to_string())
        .map_err(|_| FullAccessApprovalRefusal::InvalidTarget)
}

fn answered(
    outcome: CentralWorkOutcome<SessionActionApprovalReply>,
) -> Result<SessionActionApprovalRecord, SessionApprovalCallRefusal> {
    match outcome {
        CentralWorkOutcome::Answered(
            SessionActionApprovalReply::Pending { approval }
            | SessionActionApprovalReply::Status { approval },
        ) => Ok(*approval),
        CentralWorkOutcome::Answered(SessionActionApprovalReply::Refused { reason }) => {
            Err(SessionApprovalCallRefusal::Refused(reason))
        }
        CentralWorkOutcome::Answered(_) | CentralWorkOutcome::RefusedByCentral(_) => {
            Err(FullAccessApprovalRefusal::NotConfirmed.into())
        }
        CentralWorkOutcome::AnswerLost(_)
        | CentralWorkOutcome::RefusedByLink(_)
        | CentralWorkOutcome::NotReached(_) => {
            Err(FullAccessApprovalRefusal::CentralUnavailable.into())
        }
    }
}

/// Ask the Mac owner to allow exactly `input`'s target in its workspace. A
/// repeat while one waits answers the waiting approval.
pub(crate) async fn request_full_access(
    calls: &CentralWorkPort,
    deadline: ClockInstant,
    input: &FullAccessApprovalInput,
) -> Result<SessionApprovalSummary, SessionApprovalCallRefusal> {
    let workspace_id = input
        .workspace_id
        .parse::<WorkspaceId>()
        .map_err(|_| SessionApprovalCallRefusal::InvalidWorkspaceId(input.workspace_id.clone()))?;
    let note = input
        .note
        .clone()
        .map(JoinNote::try_from)
        .transpose()
        .map_err(|_| SessionApprovalCallRefusal::InvalidNote)?;
    let (central_session, agent_session) = match &input.target {
        FullAccessTargetInput::Create { .. } => (None, None),
        FullAccessTargetInput::Elevate {
            central_session_id,
            agent_session_id,
            ..
        } => (
            Some(
                CentralSessionId::try_from(central_session_id.clone()).map_err(|_| {
                    SessionApprovalCallRefusal::InvalidCentralSessionId(central_session_id.clone())
                })?,
            ),
            Some(
                workspace_ids::SessionId::try_from(agent_session_id.clone())
                    .map_err(|_| FullAccessApprovalRefusal::InvalidTarget)?,
            ),
        ),
    };
    let target = match (&input.target, &central_session, &agent_session) {
        (
            FullAccessTargetInput::Create {
                endpoint_id,
                operation_id,
                mode,
            },
            _,
            _,
        ) => FullAccessRequest::Create {
            endpoint_id,
            operation_id,
            mode,
        },
        (FullAccessTargetInput::Elevate { mode, .. }, Some(central), Some(agent)) => {
            FullAccessRequest::Elevate {
                central_session_id: central,
                agent_session_id: agent,
                mode,
            }
        }
        (FullAccessTargetInput::Elevate { .. }, _, _) => {
            return Err(FullAccessApprovalRefusal::InvalidTarget.into());
        }
    }
    .target()?;
    let link = calls
        .registered_link()
        .map_err(|_| FullAccessApprovalRefusal::CentralUnavailable)?;
    let record = answered(
        calls
            .call_on::<SessionActionApprovalRpc>(
                &link,
                link.enrollment().organization_id.clone(),
                SessionActionApprovalOp::RequestSessionFullAccess {
                    operation_id: operation_id()?,
                    workspace_id: workspace_id.clone(),
                    target: target.clone(),
                    requested_by_session_id: None,
                    note,
                },
                deadline,
            )
            .await,
    )?;
    let names_it = record.machine_id == link.enrollment().machine_id
        && record.workspace_id == workspace_id
        && matches!(
            &record.subject,
            central_link_protocol::person_link_rpc::SessionApprovalSubject::SessionFullAccess {
                target: approved,
                ..
            } if approved == &target
        );
    if !names_it {
        return Err(SessionApprovalCallRefusal::Mismatched);
    }
    Ok(SessionApprovalSummary::from(&record))
}

/// Read one of this Mac's session approvals as it stands now. Central closes
/// an expired pending approval when it is read.
pub(crate) async fn check_session_approval(
    calls: &CentralWorkPort,
    deadline: ClockInstant,
    approval_id: &str,
) -> Result<SessionApprovalSummary, SessionApprovalCallRefusal> {
    let approval_id = approval_id
        .parse::<SessionApprovalId>()
        .map_err(|_| SessionApprovalCallRefusal::InvalidApprovalId(approval_id.to_owned()))?;
    let link = calls
        .registered_link()
        .map_err(|_| FullAccessApprovalRefusal::CentralUnavailable)?;
    let record = answered(
        calls
            .call_on::<SessionActionApprovalRpc>(
                &link,
                link.enrollment().organization_id.clone(),
                SessionActionApprovalOp::CheckSessionActionApproval {
                    approval_id: approval_id.clone(),
                },
                deadline,
            )
            .await,
    )?;
    if record.approval_id != approval_id {
        return Err(SessionApprovalCallRefusal::Mismatched);
    }
    Ok(SessionApprovalSummary::from(&record))
}

#[cfg(test)]
#[path = "session_approval_status_test.rs"]
mod tests;
