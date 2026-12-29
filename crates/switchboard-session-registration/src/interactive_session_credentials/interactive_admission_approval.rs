//! A new interactive chat is admitted only with its Mac owner's approval
//! (`initiative/D119`, owner decision P1). Central can return an existing
//! approval on retry. Only registration consumes it and issues a secret.
use central_link_protocol::person_link_rpc::{JoinRequestState, SessionActionApprovalRecord};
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

/// A chat waiting for its Mac owner to approve its admission. The queue remembers
/// the request without granting a credential or token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingInteractiveAdmission {
    pub approval_id: SessionApprovalId,
    pub session: SessionRef,
    pub workspace_id: WorkspaceId,
    pub harness: InteractiveHarness,
    pub expires_at: Timestamp,
}

impl PendingInteractiveAdmission {
    pub(super) fn for_enrollment(
        &self,
        agent_session_id: &workspace_ids::SessionId,
        enrollment: &switchboard_message_system::WorkLinkEnrollment,
    ) -> switchboard_message_system::pending_session_admission_store::NewPendingSessionAdmission
    {
        switchboard_message_system::pending_session_admission_store::NewPendingSessionAdmission {
            approval_id: self.approval_id.clone(),
            agent_session_id: agent_session_id.clone(),
            endpoint_service_id: String::from(self.session.endpoint.service_id.clone()),
            endpoint_id: String::from(self.session.endpoint.endpoint_id.clone()),
            harness: self.harness.stored(),
            workspace_id: self.workspace_id.clone(),
            machine_id: enrollment.machine_id.clone(),
            enrollment_id: enrollment.enrollment_id.as_str().to_owned(),
            organization_id: enrollment.organization_id.as_str().to_owned(),
            expires_at: self.expires_at,
        }
    }
}

/// Why Central would not raise or honour an admission approval.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("Central refused the session admission approval: {0:?}")]
pub struct AdmissionApprovalRefused(pub SessionActionApprovalRefusal);

pub(super) enum AdmissionApprovalLookup {
    Pending(PendingInteractiveAdmission),
    Approved(SessionApprovalId),
}

impl InteractiveSessionCredentials {
    pub(crate) async fn read_admission_card(
        &self,
        link: &RegisteredWorkLink,
        id: &SessionApprovalId,
        session: &workspace_ids::SessionId,
        harness: InteractiveHarness,
        explicit: Option<&WorkspaceId>,
    ) -> Result<SessionActionApprovalRecord, InteractiveAdmissionFailure> {
        let result = self
            .calls
            .call_on::<SessionActionApprovalRpc>(
                link,
                link.enrollment().organization_id.clone(),
                SessionActionApprovalOp::CheckSessionActionApproval {
                    approval_id: id.clone(),
                },
                self.clock.monotonic_now().after(CALL_BUDGET),
            )
            .await;
        let approval = match result {
            CentralWorkOutcome::Answered(SessionActionApprovalReply::Status { approval }) => {
                *approval
            }
            CentralWorkOutcome::Answered(SessionActionApprovalReply::Refused {
                reason: SessionActionApprovalRefusal::MachineNotEnrolled {},
            }) => return Err(crate::WorkspaceSelectionError::NotEnrolled.into()),
            CentralWorkOutcome::Answered(SessionActionApprovalReply::Refused { reason }) => {
                return Err(InteractiveAdmissionFailure::ApprovalRefused(
                    AdmissionApprovalRefused(reason),
                ));
            }
            CentralWorkOutcome::RefusedByLink(r) => {
                return Err(crate::machine_workspace_read::link_error(r.status).into());
            }
            CentralWorkOutcome::NotReached(_) => {
                return Err(crate::WorkspaceSelectionError::NotReached.into());
            }
            CentralWorkOutcome::AnswerLost(_) => {
                return Err(crate::WorkspaceSelectionError::AnswerLost.into());
            }
            _ => return Err(InteractiveAdmissionFailure::CentralRefused),
        };
        let current = self
            .calls
            .registered_link()
            .map_err(|r| crate::machine_workspace_read::link_error(r.status))?;
        if &current != link
            || &approval.approval_id != id
            || approval.machine_id != link.enrollment().machine_id
            || approval.enrollment_id != link.enrollment().enrollment_id
            || explicit.is_some_and(|workspace| workspace != &approval.workspace_id)
            || approval
                .decided_by_person_id
                .as_ref()
                .is_some_and(|person| person != &approval.owner_person_id)
            || !matches!(&approval.subject,central_link_protocol::person_link_rpc::SessionApprovalSubject::SessionAdmission{agent_session_id,harness:program} if agent_session_id==session && *program==harness.harness_kind())
        {
            return Err(InteractiveAdmissionFailure::ApprovalMismatch);
        }
        Ok(approval)
    }

    /// Ask Central whether the chat still needs the owner's decision.
    pub(super) async fn request_admission_approval(
        &self,
        link: &RegisteredWorkLink,
        request: &InteractiveAdmissionRequest,
        agent_session_id: &workspace_ids::SessionId,
    ) -> Result<AdmissionApprovalLookup, InteractiveAdmissionFailure> {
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
                if admits(&approval, link, request, agent_session_id)
                    && approval.state == JoinRequestState::Pending
                    && approval.consumed_at.is_none() =>
            {
                Ok(AdmissionApprovalLookup::Pending(
                    PendingInteractiveAdmission {
                        approval_id: approval.approval_id,
                        session: request.session.clone(),
                        workspace_id: approval.workspace_id,
                        harness: request.harness,
                        expires_at: approval.expires_at,
                    },
                ))
            }
            CentralWorkOutcome::Answered(SessionActionApprovalReply::Status { approval })
                if admits(&approval, link, request, agent_session_id)
                    && approval.state == JoinRequestState::Approved
                    && approval.consumed_at.is_none() =>
            {
                Ok(AdmissionApprovalLookup::Approved(approval.approval_id))
            }
            CentralWorkOutcome::Answered(SessionActionApprovalReply::Refused {
                reason: SessionActionApprovalRefusal::MachineNotEnrolled {},
            }) => Err(crate::WorkspaceSelectionError::NotEnrolled.into()),
            CentralWorkOutcome::Answered(SessionActionApprovalReply::Refused { reason }) => Err(
                InteractiveAdmissionFailure::ApprovalRefused(AdmissionApprovalRefused(reason)),
            ),
            CentralWorkOutcome::Answered(_) | CentralWorkOutcome::RefusedByCentral(_) => {
                Err(InteractiveAdmissionFailure::CentralRefused)
            }
            CentralWorkOutcome::AnswerLost(_) => Err(InteractiveAdmissionFailure::RaiseUncertain),
            CentralWorkOutcome::RefusedByLink(r) => {
                Err(crate::machine_workspace_read::link_error(r.status).into())
            }
            CentralWorkOutcome::NotReached(_) => {
                Err(crate::WorkspaceSelectionError::NotReached.into())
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
                    creator: SessionCreator::SessionAdmissionApproval {
                        approval_id: approval_id.clone(),
                    },
                    mode,
                    title: None,
                    working_folder: None,
                    summary: None,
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
            CentralWorkOutcome::AnswerLost(_) => {
                Err(InteractiveAdmissionFailure::RegisterUncertain(approval_id))
            }
            CentralWorkOutcome::RefusedByLink(r) => {
                Err(crate::machine_workspace_read::link_error(r.status).into())
            }
            CentralWorkOutcome::NotReached(_) => {
                Err(crate::WorkspaceSelectionError::NotReached.into())
            }
        }
    }
}

/// The approval must name the chat on this Mac's current enrollment.
fn admits(
    approval: &SessionActionApprovalRecord,
    link: &RegisteredWorkLink,
    request: &InteractiveAdmissionRequest,
    agent_session_id: &workspace_ids::SessionId,
) -> bool {
    use central_link_protocol::person_link_rpc::SessionApprovalSubject;
    approval
        .decided_by_person_id
        .as_ref()
        .is_none_or(|person| person == &approval.owner_person_id)
        && approval.machine_id == link.enrollment().machine_id
        && approval.enrollment_id == link.enrollment().enrollment_id
        && approval.workspace_id == request.workspace_id
        && matches!(
            &approval.subject,
            SessionApprovalSubject::SessionAdmission { agent_session_id: approved, harness }
                if approved == agent_session_id && harness == &request.harness.harness_kind()
        )
}
