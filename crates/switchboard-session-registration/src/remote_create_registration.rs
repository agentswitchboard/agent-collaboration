//! Central-grant start admission, remote create RPC submission, and `CallMac(CreateSession)`
//! adapter for cross-Mac session creation.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use central_link_protocol::{
    SessionRequestProof,
    session_create_rpc::{
        CreateRemoteSessionRefusal, CreateRemoteSessionReply, CreateRemoteSessionRequest,
        CreateSessionRpc, CreateSessionTarget, ExecuteCreateSession, ExecuteCreateSessionReply,
        RemoteCreateCreator, RemoteFastSetting, RemoteSessionAccess, is_forbidden_remote_mode,
    },
};
use collaboration_protocol::{
    ConversationCreateOutcome, ConversationCreateRequest, ConversationOperationFailure,
    ConversationOperationFailureKind, ConversationOperationFailureStage, EndpointId, EndpointRef,
    FastSetting, NonEmptyText, OperationId, ProviderIdentity, ProviderKind,
    ProviderOperationEffect, ProviderRequestedPolicy, ProviderRequestedSettings,
    ProviderWorkingDirectory, RouterAccess, SessionId, SessionRef, UuidIdentity,
};
use fleet_identity_protocol::{EndSessionTarget, HarnessKind, RouterEndCause, SessionCreateGrant};
use switchboard_message_system::{
    CentralWorkOutcome, RegisteredWorkLink, remote_create_port::RemoteCreateExecutionPort,
};
use switchboard_session_store::ProviderRegistrationState;
use workspace_ids::{CentralSessionId, MachineId, WorkspaceId};

use crate::{
    AdmittedProviderStart, PreparedRegistration, ProviderSessionRegistration,
    ProviderStartAuthority, RegistrationFailure, attachment_uses_link,
};

impl PreparedRegistration {
    /// Returns `true` when this prepared start is authorized by a single-use
    /// Central remote-create grant (`SessionCreator::CentralGrant`).
    #[must_use]
    pub fn is_central_grant(&self) -> bool {
        matches!(
            self.creator,
            fleet_identity_protocol::SessionCreator::CentralGrant { .. }
        )
    }
}

/// Re-exported typed refusal for Host remote-create adapters without adding direct
/// `central-link-protocol` dependencies to `codex-router-host`.
pub type RemoteCreateRefusal = CreateRemoteSessionRefusal;

#[must_use]
pub fn remote_create_full_access_forbidden() -> RemoteCreateRefusal {
    CreateRemoteSessionRefusal::FullAccessForbidden {}
}

#[must_use]
pub fn remote_create_execution_failed(message: impl Into<String>) -> RemoteCreateRefusal {
    CreateRemoteSessionRefusal::execution_failed(message)
}

/// Host callback that executes one admitted provider start and returns its live registered
/// `SessionRef` once settled.
pub type RunAdmittedRemoteCreate = Arc<
    dyn Fn(
            AdmittedProviderStart,
        )
            -> Pin<Box<dyn Future<Output = Result<SessionRef, CreateRemoteSessionRefusal>> + Send>>
        + Send
        + Sync,
>;

/// Resolves the active local `ProviderSessionRegistration` and local `service_id` for
/// incoming `CallMac(CreateSession)` execution.
pub type LookupRemoteCreateRuntime =
    Arc<dyn Fn(ProviderKind) -> Option<(ProviderSessionRegistration, EndpointRef)> + Send + Sync>;

/// Builds a [`RemoteCreateExecutionPort`] that validates incoming `CallMac(CreateSession)`
/// requests, admits them through `ProviderSessionRegistration::admit_central_grant_start`,
/// runs the Host's admitted create callback, and returns `{ session, central_session_id }`.
#[must_use]
pub fn remote_create_executor(
    lookup: LookupRemoteCreateRuntime,
    run_admitted: RunAdmittedRemoteCreate,
) -> Arc<dyn RemoteCreateExecutionPort> {
    Arc::new(CentralGrantCreateExecutor {
        lookup,
        run_admitted,
    })
}

struct CentralGrantCreateExecutor {
    lookup: LookupRemoteCreateRuntime,
    run_admitted: RunAdmittedRemoteCreate,
}

impl RemoteCreateExecutionPort for CentralGrantCreateExecutor {
    fn execute_create_session(
        &self,
        target: CreateSessionTarget,
        request: ExecuteCreateSession,
    ) -> Pin<Box<dyn Future<Output = ExecuteCreateSessionReply> + Send + 'static>> {
        let lookup = Arc::clone(&self.lookup);
        let run_admitted = Arc::clone(&self.run_admitted);
        Box::pin(async move {
            if is_forbidden_remote_mode(&request.mode) {
                return ExecuteCreateSessionReply::Refused {
                    reason: CreateRemoteSessionRefusal::FullAccessForbidden {},
                };
            }
            let provider = match request.agent_program {
                HarnessKind::Claude => ProviderKind::ClaudeCode,
                HarnessKind::Cursor => ProviderKind::Cursor,
                HarnessKind::Codex => {
                    return ExecuteCreateSessionReply::Refused {
                        reason: CreateRemoteSessionRefusal::UnsupportedProgram {},
                    };
                }
            };
            let Some((registrar, endpoint)) = (lookup)(provider) else {
                return ExecuteCreateSessionReply::Refused {
                    reason: CreateRemoteSessionRefusal::UnsupportedProgram {},
                };
            };
            let create_request = match build_local_create_request(&endpoint, &request) {
                Ok(built) => built,
                Err(reason) => return ExecuteCreateSessionReply::Refused { reason },
            };
            let parent = match &request.creator {
                RemoteCreateCreator::Owner {} => None,
                RemoteCreateCreator::ParentSession {
                    parent_central_session_id,
                } => Some(parent_central_session_id.clone()),
            };
            let admitted = match registrar.admit_central_grant_start(
                create_request,
                request.grant,
                request.workspace_id,
                parent,
            ) {
                Ok(admitted) => admitted,
                Err(error) => {
                    return ExecuteCreateSessionReply::Refused {
                        reason: CreateRemoteSessionRefusal::execution_failed(error.message()),
                    };
                }
            };
            let session_ref = match (run_admitted)(admitted).await {
                Ok(session_ref) => session_ref,
                Err(reason) => return ExecuteCreateSessionReply::Refused { reason },
            };
            let central_session_id =
                match registrar.registered_central_session_id(&session_ref).await {
                    Ok(Some(id)) => id,
                    Ok(None) | Err(_) => {
                        return ExecuteCreateSessionReply::Refused {
                            reason: CreateRemoteSessionRefusal::execution_failed(
                                "created session is missing its Central registration record",
                            ),
                        };
                    }
                };
            let wire_session_id =
                match workspace_ids::SessionId::try_from(String::from(session_ref.session_id)) {
                    Ok(id) => id,
                    Err(_) => {
                        return ExecuteCreateSessionReply::Refused {
                            reason: CreateRemoteSessionRefusal::execution_failed(
                                "created session ID is invalid for Central wire",
                            ),
                        };
                    }
                };
            ExecuteCreateSessionReply::Created {
                session: workspace_ids::SessionRef {
                    machine_id: target.machine_id,
                    session_id: wire_session_id,
                },
                central_session_id,
            }
        })
    }
}

fn build_local_create_request(
    endpoint: &EndpointRef,
    request: &ExecuteCreateSession,
) -> Result<ConversationCreateRequest, CreateRemoteSessionRefusal> {
    let operation_id = OperationId::try_from(request.operation_id.clone()).map_err(|_| {
        CreateRemoteSessionRefusal::execution_failed("operationId must be a valid UUIDv7")
    })?;
    let working_directory = ProviderWorkingDirectory::try_from(request.working_directory.clone())
        .map_err(|_| {
        CreateRemoteSessionRefusal::execution_failed(
            "workingDirectory must be a valid absolute path",
        )
    })?;
    let work_roots = request
        .work_roots
        .iter()
        .map(|root| {
            ProviderWorkingDirectory::try_from(root.clone()).map_err(|_| {
                CreateRemoteSessionRefusal::execution_failed(
                    "workRoots entries must be valid absolute paths",
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let actor_label = match &request.creator {
        RemoteCreateCreator::Owner {} => "central-owner".to_owned(),
        RemoteCreateCreator::ParentSession {
            parent_central_session_id,
        } => format!("central-parent:{}", parent_central_session_id.as_str()),
    };
    let actor_session_id = SessionId::try_from(actor_label).map_err(|_| {
        CreateRemoteSessionRefusal::execution_failed("invalid remote creator label")
    })?;
    let actor = ProviderIdentity::Session(SessionRef {
        endpoint: endpoint.clone(),
        session_id: actor_session_id,
    });
    let access = match request.access {
        RemoteSessionAccess::WriteRestricted => RouterAccess::WriteRestricted,
        RemoteSessionAccess::WorkspaceWrite => RouterAccess::WorkspaceWrite,
    };
    let fast = request.fast.map(|setting| match setting {
        RemoteFastSetting::Off => FastSetting::Off,
        RemoteFastSetting::Auto => FastSetting::Auto,
    });
    Ok(ConversationCreateRequest {
        operation_id,
        endpoint: endpoint.clone(),
        generation: None,
        working_directory,
        created_by: actor.clone(),
        approver: actor,
        requested_policy: ProviderRequestedPolicy { access },
        settings: Some(ProviderRequestedSettings {
            mode: Some(request.mode.clone()),
            model: request.model.clone(),
            effort: request.effort.clone(),
            fast,
        }),
        work_roots,
    })
}

impl ProviderSessionRegistration {
    /// Admits one remote provider session start authorized by a single-use Central grant
    /// delivered over `CallMac(CreateSession)`.
    pub fn admit_central_grant_start(
        &self,
        request: ConversationCreateRequest,
        grant: SessionCreateGrant,
        workspace: WorkspaceId,
        parent: Option<CentralSessionId>,
    ) -> Result<AdmittedProviderStart, RegistrationFailure> {
        self.admit_exact_start(
            request,
            ProviderStartAuthority::CentralGrant {
                grant,
                workspace,
                parent,
            },
        )
    }

    /// Unseals the local registered session's Hop 2 proof (`CentralSessionId` + `SessionSecret`)
    /// bound to the currently active work link for forwarding on a `CreateSession` RPC to Central.
    pub async fn session_request_proof(
        &self,
        session: &SessionRef,
    ) -> Result<(RegisteredWorkLink, SessionRequestProof), RegistrationFailure> {
        let link = self
            .registered_link()
            .map_err(|_| RegistrationFailure::LinkChanged)?;
        let state = self
            .store
            .lock()
            .await
            .provider_registration_state(session)
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        let Some(ProviderRegistrationState::Registered {
            attachment,
            binding,
        }) = state
        else {
            return Err(RegistrationFailure::Authority);
        };
        if !attachment_uses_link(&attachment, &link) {
            return Err(RegistrationFailure::Authority);
        }
        let secret = match self.open_binding(session, &attachment, &binding).await {
            Ok(secret) => secret,
            Err(failure) => {
                let _ended = self
                    .end(
                        &link,
                        session,
                        &attachment,
                        EndSessionTarget::CentralId {
                            session_id: binding.central_session_id,
                        },
                        RouterEndCause::GivenUp {},
                    )
                    .await;
                return Err(failure);
            }
        };
        Ok((
            link,
            SessionRequestProof {
                central_session_id: binding.central_session_id,
                secret,
            },
        ))
    }

    /// Returns the Central session ID assigned to a locally registered provider session.
    pub async fn registered_central_session_id(
        &self,
        session: &SessionRef,
    ) -> Result<Option<CentralSessionId>, RegistrationFailure> {
        let state = self
            .store
            .lock()
            .await
            .provider_registration_state(session)
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        Ok(match state {
            Some(ProviderRegistrationState::Registered { binding, .. }) => {
                Some(binding.central_session_id)
            }
            _ => None,
        })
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
        let endpoint_str = String::from(endpoint.endpoint_id.clone());
        let agent_program = match ProviderKind::from_canonical_endpoint_id(&endpoint_str) {
            Some(ProviderKind::ClaudeCode) => HarnessKind::Claude,
            Some(ProviderKind::Cursor) => HarnessKind::Cursor,
            Some(ProviderKind::Antigravity) | None => {
                return Err(remote_failure(
                    ConversationOperationFailureKind::UnsupportedCapability,
                    "remote session creation supports Claude and Cursor provider endpoints",
                    op_id,
                    endpoint,
                ));
            }
        };
        let Some(mode) = request
            .settings
            .as_ref()
            .and_then(|settings| settings.mode.as_deref())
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
        let target_machine_id = MachineId::try_from(String::from(endpoint.service_id.clone()))
            .map_err(|_| {
                remote_failure(
                    ConversationOperationFailureKind::InvalidRequest,
                    "remote endpoint serviceId must be a valid machine ID",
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
            .and_then(|settings| settings.fast)
            .map(|setting| match setting {
                FastSetting::Off => RemoteFastSetting::Off,
                FastSetting::Auto => RemoteFastSetting::Auto,
            });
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
            delegate: true,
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
            CentralWorkOutcome::Answered(CreateRemoteSessionReply::Created { target, .. }) => {
                let service_id = UuidIdentity::try_from(target.machine_id.as_str().to_owned())
                    .map_err(|_| {
                        remote_failure(
                            ConversationOperationFailureKind::ProtocolViolation,
                            "Central returned an invalid target machine ID",
                            op_id.clone(),
                            endpoint.clone(),
                        )
                    })?;
                let session_id = SessionId::try_from(target.session_id.as_str().to_owned())
                    .map_err(|_| {
                        remote_failure(
                            ConversationOperationFailureKind::ProtocolViolation,
                            "Central returned an invalid target session ID",
                            op_id.clone(),
                            endpoint.clone(),
                        )
                    })?;
                let created_endpoint = EndpointRef {
                    service_id,
                    endpoint_id: EndpointId::try_from(endpoint_str).unwrap_or(endpoint.endpoint_id),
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
                Err(map_remote_refusal(reason, op_id, endpoint))
            }
            CentralWorkOutcome::RefusedByCentral(reason) => Err(remote_failure(
                ConversationOperationFailureKind::AuthenticationRequired,
                &format!("Central refused remote session creation: {reason:?}"),
                op_id,
                endpoint,
            )),
            CentralWorkOutcome::RefusedByLink(_)
            | CentralWorkOutcome::NotReached(_)
            | CentralWorkOutcome::AnswerLost(_) => Err(remote_failure(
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
    operation_id: OperationId,
    endpoint: EndpointRef,
) -> ConversationOperationFailure {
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
        CreateRemoteSessionRefusal::WorkspaceCollaborationRequired {} => (
            ConversationOperationFailureKind::AuthenticationRequired,
            "cross-workspace delegate creation requires bilateral workspace collaboration"
                .to_owned(),
        ),
        CreateRemoteSessionRefusal::ParentNotActive {} => (
            ConversationOperationFailureKind::AuthenticationRequired,
            "the parent session is no longer active".to_owned(),
        ),
        CreateRemoteSessionRefusal::ParentIsDelegate {} => (
            ConversationOperationFailureKind::AuthenticationRequired,
            "a delegate session cannot create another delegate".to_owned(),
        ),
        CreateRemoteSessionRefusal::FullAccessForbidden {} => (
            ConversationOperationFailureKind::AuthenticationRequired,
            "full-access permission bypass modes are refused for remote session creation"
                .to_owned(),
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
            "the target Mac does not support the requested agent program".to_owned(),
        ),
        CreateRemoteSessionRefusal::ExecutionFailed { message } => {
            (ConversationOperationFailureKind::Unavailable, message)
        }
    };
    remote_failure(kind, &message, operation_id, endpoint)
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
        effect: ProviderOperationEffect::Unknown,
        message,
        operation_id: Some(operation_id),
        invalid_setting: None,
        provider_code: None,
        target: None,
        endpoint: Some(endpoint),
        availability: None,
    }
}
