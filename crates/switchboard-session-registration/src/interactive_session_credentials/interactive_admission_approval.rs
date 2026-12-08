//! A new interactive chat is admitted only with its Mac owner's approval
//! (`initiative/D119`, owner decision P1). Without an approval id the Mac asks
//! Central for a `session_admission` approval and stores nothing; with one it
//! registers the chat as `SessionAdmissionApproval`, which Central uses once
//! inside the registration. There is no operator fallback.
use central_link_protocol::person_link_rpc::SessionActionApprovalRecord;
use central_link_protocol::session_action_approval_rpc::{
    SessionActionApprovalOp, SessionActionApprovalRefusal, SessionActionApprovalReply,
    SessionActionApprovalRpc,
};
use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{
    RegisterFleetSession, RegisterFleetSessionReply, RegisterMode, RegisterSessionRefusal,
    SessionCreator, SessionKind, SessionSecret,
};
use switchboard_message_system::{CentralWorkOutcome, RegisteredWorkLink};
use workspace_ids::{CentralSessionId, RequestId, SessionApprovalId, WorkspaceId};
/// Central's instants, as its approval records carry them.
type Timestamp = chrono::DateTime<chrono::Utc>;

use super::{
    InteractiveAdmissionFailure, InteractiveAdmissionRequest, InteractiveSessionCredentials,
};
use crate::{CALL_BUDGET, InteractiveHarness};

/// A chat waiting for its Mac owner to approve its admission. Nothing was
/// stored and no token was issued.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingInteractiveAdmission {
    pub approval_id: SessionApprovalId,
    pub session: SessionRef,
    pub workspace_id: WorkspaceId,
    pub harness: InteractiveHarness,
    pub expires_at: Timestamp,
}

/// Why Central would not raise or honour an admission approval.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("Central refused the session admission approval: {0:?}")]
pub struct AdmissionApprovalRefused(pub SessionActionApprovalRefusal);

impl InteractiveSessionCredentials {
    /// Ask Central for the Mac owner's approval to admit this chat. A repeat
    /// while one waits answers the waiting approval.
    pub(super) async fn request_admission_approval(
        &self,
        link: &RegisteredWorkLink,
        request: &InteractiveAdmissionRequest,
        agent_session_id: &workspace_ids::SessionId,
    ) -> Result<PendingInteractiveAdmission, InteractiveAdmissionFailure> {
        let operation_id = RequestId::try_from(uuid::Uuid::now_v7().to_string())
            .map_err(|_| InteractiveAdmissionFailure::Store)?;
        let outcome = self
            .calls
            .call_on::<SessionActionApprovalRpc>(
                link,
                link.enrollment().organization_id.clone(),
                SessionActionApprovalOp::RequestSessionAdmission {
                    operation_id,
                    workspace_id: request.workspace_id.clone(),
                    agent_session_id: agent_session_id.clone(),
                    harness: request.harness.harness_kind(),
                },
                self.clock.monotonic_now().after(CALL_BUDGET),
            )
            .await;
        match outcome {
            CentralWorkOutcome::Answered(SessionActionApprovalReply::Pending { approval })
                if admits(&approval, link, request, agent_session_id) =>
            {
                Ok(PendingInteractiveAdmission {
                    approval_id: approval.approval_id,
                    session: request.session.clone(),
                    workspace_id: approval.workspace_id,
                    harness: request.harness,
                    expires_at: approval.expires_at,
                })
            }
            CentralWorkOutcome::Answered(SessionActionApprovalReply::Refused { reason }) => Err(
                InteractiveAdmissionFailure::ApprovalRefused(AdmissionApprovalRefused(reason)),
            ),
            CentralWorkOutcome::Answered(_) | CentralWorkOutcome::RefusedByCentral(_) => {
                Err(InteractiveAdmissionFailure::CentralRefused)
            }
            CentralWorkOutcome::AnswerLost(_)
            | CentralWorkOutcome::RefusedByLink(_)
            | CentralWorkOutcome::NotReached(_) => {
                Err(InteractiveAdmissionFailure::CentralUnavailable)
            }
        }
    }

    /// Registers the chat with its approved `approval_id` and answers its
    /// Central id and secret. An initial register uses the approval once. When
    /// Central answers that the approval is spent or the address is taken,
    /// the Mac may have lost the answer to its own earlier register, or failed
    /// to save its secret: one crash-recovery register under the same approval
    /// (D95) re-issues the secret of that session while it was never
    /// confirmed. Central refuses it for any other chat, or once the session
    /// has used its secret, and the initial failure is answered then.
    pub(super) async fn register_with_recovery(
        &self,
        link: &RegisteredWorkLink,
        request: &InteractiveAdmissionRequest,
        agent_session_id: &workspace_ids::SessionId,
        approval_id: SessionApprovalId,
    ) -> Result<(CentralSessionId, SessionSecret), InteractiveAdmissionFailure> {
        let initial = self
            .register(
                link,
                request,
                agent_session_id,
                approval_id.clone(),
                RegisterMode::Initial {},
            )
            .await;
        match initial {
            Err(
                InteractiveAdmissionFailure::RegisteredWithoutLocalCredential
                | InteractiveAdmissionFailure::Refused(
                    RegisterSessionRefusal::AdmissionApprovalNotUsable {},
                ),
            ) => {}
            settled => return settled,
        }
        match self
            .register(
                link,
                request,
                agent_session_id,
                approval_id,
                RegisterMode::CrashRecovery {},
            )
            .await
        {
            Ok(recovered) => Ok(recovered),
            Err(InteractiveAdmissionFailure::Refused(
                RegisterSessionRefusal::AdmissionApprovalNotUsable {},
            )) => initial,
            Err(failure) => Err(failure),
        }
    }

    async fn register(
        &self,
        link: &RegisteredWorkLink,
        request: &InteractiveAdmissionRequest,
        agent_session_id: &workspace_ids::SessionId,
        approval_id: SessionApprovalId,
        mode: RegisterMode,
    ) -> Result<(CentralSessionId, SessionSecret), InteractiveAdmissionFailure> {
        let outcome = self
            .calls
            .call_on::<RegisterFleetSessionRpc>(
                link,
                link.enrollment().organization_id.clone(),
                RegisterFleetSession {
                    agent_session_id: agent_session_id.clone(),
                    workspace_id: Some(request.workspace_id.clone()),
                    agent_program: request.harness.harness_kind(),
                    session_kind: SessionKind::Ordinary {},
                    creator: SessionCreator::SessionAdmissionApproval { approval_id },
                    mode,
                    title: None,
                },
                self.clock.monotonic_now().after(CALL_BUDGET),
            )
            .await;
        match outcome {
            CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
                central_session_id,
                address,
                secret,
            }) if address.machine_id == link.enrollment().machine_id
                && &address.session_id == agent_session_id =>
            {
                Ok((central_session_id, secret))
            }
            CentralWorkOutcome::Answered(RegisterFleetSessionReply::AlreadyRegistered {}) => {
                Err(InteractiveAdmissionFailure::RegisteredWithoutLocalCredential)
            }
            CentralWorkOutcome::Answered(RegisterFleetSessionReply::AddressEnded {}) => {
                Err(InteractiveAdmissionFailure::AddressEnded)
            }
            CentralWorkOutcome::Answered(RegisterFleetSessionReply::Refused { reason }) => {
                Err(InteractiveAdmissionFailure::Refused(reason))
            }
            CentralWorkOutcome::Answered(_) | CentralWorkOutcome::RefusedByCentral(_) => {
                Err(InteractiveAdmissionFailure::CentralRefused)
            }
            CentralWorkOutcome::AnswerLost(_)
            | CentralWorkOutcome::RefusedByLink(_)
            | CentralWorkOutcome::NotReached(_) => {
                Err(InteractiveAdmissionFailure::CentralUnavailable)
            }
        }
    }
}

/// The pending approval Central answered is for exactly this chat on this Mac.
fn admits(
    approval: &SessionActionApprovalRecord,
    link: &RegisteredWorkLink,
    request: &InteractiveAdmissionRequest,
    agent_session_id: &workspace_ids::SessionId,
) -> bool {
    use central_link_protocol::person_link_rpc::SessionApprovalSubject;
    approval.machine_id == link.enrollment().machine_id
        && approval.workspace_id == request.workspace_id
        && matches!(
            &approval.subject,
            SessionApprovalSubject::SessionAdmission { agent_session_id: approved, harness }
                if approved == agent_session_id && harness == &request.harness.harness_kind()
        )
}
