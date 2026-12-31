//! Outbound cross-Mac `CentralCall::CreateSession` submission and start-authority admission.

use std::{sync::Arc, time::Duration};

use central_link_protocol::session_create_rpc::{
    CreateRemoteSessionRefusal, CreateRemoteSessionReply, CreateRemoteSessionRequest,
    CreateSessionRpc, RemoteSessionAccess, is_forbidden_remote_mode,
};
use collaboration_protocol::{
    ConversationCreateOutcome, ConversationCreateRequest, ConversationOperationFailure,
    ConversationOperationFailureKind, ConversationOperationFailureStage, EndpointId, EndpointRef,
    NonEmptyText, OperationId, ProviderKind, ProviderOperationEffect, RouterAccess, SessionId,
    SessionRef, UuidIdentity,
};
use fleet_identity_protocol::HarnessKind;
use router_clock::RuntimeClock;
use switchboard_message_system::{CallNotReached, CentralWorkOutcome, CentralWorkPort};
use workspace_ids::{MachineId, WorkspaceId};

use crate::{
    AdmittedProviderStart, ProviderSessionRegistration, ProviderStartAuthority, RegistrationFailure,
};

impl ProviderSessionRegistration {
    #[must_use]
    pub fn central_calls(&self) -> &CentralWorkPort {
        &self.calls
    }

    #[must_use]
    pub fn clock(&self) -> &Arc<dyn RuntimeClock> {
        &self.clock
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn admit_fixture_start(
        &self,
        request: ConversationCreateRequest,
        authority: ProviderStartAuthority,
    ) -> Result<AdmittedProviderStart, RegistrationFailure> {
        self.admit_exact_start(request, authority)
    }

    pub(crate) fn admit_exact_start(
        &self,
        request: ConversationCreateRequest,
        authority: ProviderStartAuthority,
    ) -> Result<AdmittedProviderStart, RegistrationFailure> {
        let link = self
            .registered_link()
            .map_err(|_| RegistrationFailure::LinkChanged)?;
        Ok(AdmittedProviderStart {
            request,
            authority,
            link,
        })
    }

    /// Admits one provider session start requested by a verified live parent
    /// session on this Mac.
    pub fn admit_session_start(
        &self,
        request: ConversationCreateRequest,
        creator: SessionRef,
        workspace: Option<WorkspaceId>,
    ) -> Result<AdmittedProviderStart, RegistrationFailure> {
        let session_kind = request.session_kind.unwrap_or_default();
        self.admit_exact_start(
            request,
            ProviderStartAuthority::Session {
                creator,
                workspace,
                session_kind,
            },
        )
    }

    /// Submits a cross-Mac `CentralCall::CreateSession` request to Central on behalf of an
    /// authenticated live Parent session on this Mac, returning the created target session.
    #[expect(
        clippy::result_large_err,
        reason = "ConversationOperationFailure is the collaboration-protocol wire error type."
    )]
    pub async fn submit_remote_create_from_session(
        &self,
        request: &ConversationCreateRequest,
        creator: &SessionRef,
        workspace: Option<WorkspaceId>,
        timeout: Duration,
    ) -> Result<ConversationCreateOutcome, ConversationOperationFailure> {
        let op_id = request.operation_id.clone();
        let endpoint = request.endpoint.clone();
        if request.created_by.session() != Some(creator) {
            return Err(remote_failure(
                ConversationOperationFailureKind::AuthenticationRequired,
                "createdBy does not match the authenticated Hop 1 MCP session",
                op_id,
                endpoint,
            ));
        }
        if request.full_access_approval_id.is_some() {
            return Err(remote_failure(
                ConversationOperationFailureKind::AuthenticationRequired,
                "fullAccessApprovalId is not supported on cross-Mac remote session creation",
                op_id,
                endpoint,
            ));
        }
        let endpoint_str = String::from(endpoint.endpoint_id.clone());
        let (agent_program, program_name) = match ProviderKind::from_canonical_endpoint_id(
            &endpoint_str,
        ) {
            Some(ProviderKind::ClaudeCode) => (HarnessKind::Claude, "Claude"),
            Some(ProviderKind::Cursor) => (HarnessKind::Cursor, "Cursor"),
            Some(ProviderKind::Antigravity) => (HarnessKind::Antigravity, "Antigravity"),
            None if endpoint_str == "codex-local" => (HarnessKind::Codex, "Codex"),
            None => {
                return Err(remote_failure(
                    ConversationOperationFailureKind::UnsupportedCapability,
                    "remote session creation supports Claude, Codex, Cursor, and Antigravity provider endpoints",
                    op_id,
                    endpoint,
                ));
            }
        };
        let Some(mode) = request
            .settings
            .as_ref()
            .and_then(|settings| settings.mode.as_deref())
            .or((agent_program == HarnessKind::Codex).then_some("auto"))
        else {
            return Err(remote_failure(
                ConversationOperationFailureKind::InvalidSetting,
                "a mode is required for remote provider session creation",
                op_id,
                endpoint,
            ));
        };
        if is_forbidden_remote_mode(mode) {
            return Err(remote_failure(
                ConversationOperationFailureKind::AuthenticationRequired,
                "full-access permission bypass modes are refused for remote session creation",
                op_id,
                endpoint,
            ));
        }
        if agent_program == HarnessKind::Codex
            && let Err(reason) =
                crate::create_admission_policy::check_remote_codex_settings(request)
        {
            return Err(remote_failure(
                ConversationOperationFailureKind::InvalidSetting,
                reason,
                op_id,
                endpoint,
            ));
        }
        let Some(raw_target_machine_id) = request.target_machine_id.as_deref() else {
            return Err(remote_failure(
                ConversationOperationFailureKind::InvalidRequest,
                "cross-Mac session creation requires an explicit targetMachineId",
                op_id,
                endpoint,
            ));
        };
        let target_machine_id =
            MachineId::try_from(raw_target_machine_id.to_owned()).map_err(|_| {
                remote_failure(
                    ConversationOperationFailureKind::InvalidRequest,
                    "targetMachineId must be a valid enrolled machine ID",
                    op_id.clone(),
                    endpoint.clone(),
                )
            })?;
        let (link, proof) = self.session_request_proof(creator).await.map_err(|error| {
            remote_failure(
                ConversationOperationFailureKind::AuthenticationRequired,
                error.message(),
                op_id.clone(),
                endpoint.clone(),
            )
        })?;
        let access = match request.requested_policy.access {
            RouterAccess::WriteRestricted => RemoteSessionAccess::WriteRestricted,
            RouterAccess::WorkspaceWrite => RemoteSessionAccess::WorkspaceWrite,
        };
        let fast = request
            .settings
            .as_ref()
            .and_then(|settings| settings.fast.clone());
        if fast.as_deref().is_some_and(|value| value.trim().is_empty()) {
            return Err(remote_failure(
                ConversationOperationFailureKind::InvalidSetting,
                "fast setting value must be nonempty",
                op_id,
                endpoint,
            ));
        }
        let wire_request = CreateRemoteSessionRequest {
            operation_id: op_id.as_str().to_owned(),
            target_machine_id,
            workspace_id: workspace,
            agent_program,
            working_directory: String::from(request.working_directory.clone()),
            access,
            mode: mode.to_owned(),
            model: request
                .settings
                .as_ref()
                .and_then(|settings| settings.model.clone()),
            effort: request
                .settings
                .as_ref()
                .and_then(|settings| settings.effort.clone()),
            fast,
            work_roots: request
                .work_roots
                .iter()
                .map(|root| String::from(root.clone()))
                .collect(),
            caller_session: Some(proof),
            delegate: request.session_kind.unwrap_or_default()
                == collaboration_protocol::RequestedSessionKind::Delegate,
        };
        let budget = timeout.min(Duration::from_secs(60));
        let deadline = self.clock.monotonic_now().after(budget);
        let outcome = self
            .calls
            .call_on::<CreateSessionRpc>(
                &link,
                link.enrollment().organization_id.clone(),
                wire_request,
                deadline,
            )
            .await;
        match outcome {
            CentralWorkOutcome::Answered(CreateRemoteSessionReply::Created {
                target,
                provider_endpoint,
                ..
            }) => {
                let service_id =
                    UuidIdentity::try_from(provider_endpoint.service_id).map_err(|_| {
                        uncertain_remote_failure(
                            ConversationOperationFailureKind::ProtocolViolation,
                            "target Mac returned an invalid providerEndpoint.serviceId",
                            op_id.clone(),
                            endpoint.clone(),
                        )
                    })?;
                let endpoint_id =
                    EndpointId::try_from(provider_endpoint.endpoint_id).map_err(|_| {
                        uncertain_remote_failure(
                            ConversationOperationFailureKind::ProtocolViolation,
                            "target Mac returned an invalid providerEndpoint.endpointId",
                            op_id.clone(),
                            endpoint.clone(),
                        )
                    })?;
                let session_id = SessionId::try_from(target.session_id.as_str().to_owned())
                    .map_err(|_| {
                        uncertain_remote_failure(
                            ConversationOperationFailureKind::ProtocolViolation,
                            "Central returned an invalid target session ID",
                            op_id.clone(),
                            endpoint.clone(),
                        )
                    })?;
                let created_endpoint = EndpointRef {
                    service_id,
                    endpoint_id,
                };
                Ok(ConversationCreateOutcome::Created {
                    operation_id: op_id,
                    target: SessionRef {
                        endpoint: created_endpoint,
                        session_id,
                    },
                    effective_settings: None,
                    permission_differences: Vec::new(),
                })
            }
            CentralWorkOutcome::Answered(CreateRemoteSessionReply::Refused { reason }) => {
                Err(map_remote_refusal(reason, program_name, op_id, endpoint))
            }
            CentralWorkOutcome::RefusedByCentral(reason) => Err(remote_failure(
                ConversationOperationFailureKind::AuthenticationRequired,
                &format!("Central refused remote session creation: {reason:?}"),
                op_id,
                endpoint,
            )),
            CentralWorkOutcome::AnswerLost(_) => Err(uncertain_remote_failure(
                ConversationOperationFailureKind::Unavailable,
                "Central may have created the remote session. Reconcile the original operation before retrying.",
                op_id,
                endpoint,
            )),
            CentralWorkOutcome::NotReached(CallNotReached::WaitLineDeadline) => {
                Err(remote_failure(
                    ConversationOperationFailureKind::Unavailable,
                    "The queue wait timed out. Nothing was sent. Try again.",
                    op_id,
                    endpoint,
                ))
            }
            CentralWorkOutcome::NotReached(CallNotReached::LaneFull) => Err(remote_failure(
                ConversationOperationFailureKind::Unavailable,
                "Central is busy. Nothing was sent. Try again.",
                op_id,
                endpoint,
            )),
            CentralWorkOutcome::RefusedByLink(_)
            | CentralWorkOutcome::NotReached(
                CallNotReached::InvalidFrame | CallNotReached::Ended(_),
            ) => Err(remote_failure(
                ConversationOperationFailureKind::Unavailable,
                "Central link unavailable while creating remote session",
                op_id,
                endpoint,
            )),
        }
    }
}

fn map_remote_refusal(
    reason: CreateRemoteSessionRefusal,
    program: &str,
    operation_id: OperationId,
    endpoint: EndpointRef,
) -> ConversationOperationFailure {
    let effect = if matches!(reason, CreateRemoteSessionRefusal::ExecutionFailed { .. }) {
        ProviderOperationEffect::Unknown
    } else {
        ProviderOperationEffect::None
    };
    let (kind, message): (ConversationOperationFailureKind, String) = match reason {
        CreateRemoteSessionRefusal::AuthenticationRequired {} => (
            ConversationOperationFailureKind::AuthenticationRequired,
            "remote session creation requires an authenticated live parent session".to_owned(),
        ),
        CreateRemoteSessionRefusal::CallerMismatch {} => (
            ConversationOperationFailureKind::AuthenticationRequired,
            "remote session creation caller does not match the requested role".to_owned(),
        ),
        CreateRemoteSessionRefusal::WorkspaceRequired {} => (
            ConversationOperationFailureKind::InvalidRequest,
            "a workspaceId is required".to_owned(),
        ),
        CreateRemoteSessionRefusal::WorkspaceNotFound {} => (
            ConversationOperationFailureKind::NotFound,
            "the requested workspace does not exist".to_owned(),
        ),
        CreateRemoteSessionRefusal::WorkspaceNotActive {} => (
            ConversationOperationFailureKind::Unavailable,
            "the requested workspace is not active".to_owned(),
        ),
        CreateRemoteSessionRefusal::WorkspaceNotAllowed {} => (
            ConversationOperationFailureKind::AuthenticationRequired,
            "the target Mac is not allowed to use the requested workspace".to_owned(),
        ),
        CreateRemoteSessionRefusal::CrossWorkspaceDelegateDenied {} => (
            ConversationOperationFailureKind::CrossWorkspaceDelegateDenied,
            fleet_identity_protocol::CROSS_WORKSPACE_DELEGATE_MESSAGE.to_owned(),
        ),
        CreateRemoteSessionRefusal::MachineOwnerNotMember {} => (
            ConversationOperationFailureKind::MachineOwnerNotMember,
            RegistrationFailure::Refused(
                fleet_identity_protocol::RegisterSessionRefusal::MachineOwnerNotMember {},
            )
            .message()
            .into(),
        ),
        CreateRemoteSessionRefusal::CreatorNotAllowed {} => (
            ConversationOperationFailureKind::CreatorNotAllowed,
            RegistrationFailure::Authority.message().into(),
        ),
        CreateRemoteSessionRefusal::ParentNotActive {} => (
            ConversationOperationFailureKind::AuthenticationRequired,
            "the parent session is no longer active".to_owned(),
        ),
        CreateRemoteSessionRefusal::ParentIsDelegate {} => (
            ConversationOperationFailureKind::AuthenticationRequired,
            "Central refused the delegate parent under a legacy depth limit".to_owned(),
        ),
        CreateRemoteSessionRefusal::FullAccessForbidden {} => (
            ConversationOperationFailureKind::AuthenticationRequired,
            "full-access permission bypass modes are refused for remote session creation"
                .to_owned(),
        ),
        CreateRemoteSessionRefusal::MachineRequiresUpdate { machine_label } => (
            ConversationOperationFailureKind::UnsupportedCapability,
            format!("update the Router on {machine_label}"),
        ),
        CreateRemoteSessionRefusal::MachineOffline {} => (
            ConversationOperationFailureKind::Unavailable,
            "the target Mac is currently offline".to_owned(),
        ),
        CreateRemoteSessionRefusal::MachineDoesNotHandleCreate {} => (
            ConversationOperationFailureKind::UnsupportedCapability,
            "the target Mac does not advertise remote session creation".to_owned(),
        ),
        CreateRemoteSessionRefusal::UnsupportedProgram {} => (
            ConversationOperationFailureKind::UnsupportedCapability,
            format!(
                "{program} is not ready on that Mac: not installed, switched off, or not signed in. `codex-router doctor` there says whether it is installed and switched on"
            ),
        ),
        CreateRemoteSessionRefusal::ExecutionFailed { message } => {
            (ConversationOperationFailureKind::Unavailable, message)
        }
    };
    let mut failure = remote_failure(kind, &message, operation_id, endpoint);
    failure.effect = effect;
    failure
}

fn uncertain_remote_failure(
    kind: ConversationOperationFailureKind,
    message: &str,
    operation_id: OperationId,
    endpoint: EndpointRef,
) -> ConversationOperationFailure {
    ConversationOperationFailure {
        effect: ProviderOperationEffect::Unknown,
        ..remote_failure(kind, message, operation_id, endpoint)
    }
}

fn remote_failure(
    kind: ConversationOperationFailureKind,
    message: &str,
    operation_id: OperationId,
    endpoint: EndpointRef,
) -> ConversationOperationFailure {
    #[expect(
        clippy::expect_used,
        reason = "static non-empty ASCII fallback literal always satisfies NonEmptyText"
    )]
    let message = NonEmptyText::try_from(message.to_owned())
        .or_else(|_| NonEmptyText::try_from("remote session creation failed".to_owned()))
        .expect("static fallback message is non-empty");
    ConversationOperationFailure {
        kind,
        stage: ConversationOperationFailureStage::Dispatch,
        effect: ProviderOperationEffect::None,
        message,
        operation_id: Some(operation_id),
        invalid_setting: None,
        provider_code: None,
        target: None,
        endpoint: Some(endpoint),
        availability: None,
    }
}

#[cfg(test)]
#[path = "remote_create_submit_test.rs"]
mod tests;
