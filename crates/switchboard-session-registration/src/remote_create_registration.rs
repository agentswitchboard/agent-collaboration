//! Central-grant start admission and `CallMac(CreateSession)` adapter for cross-Mac session creation.

use std::{future::Future, pin::Pin, sync::Arc};

use central_link_protocol::{
    SessionRequestProof,
    session_create_rpc::{
        CreateRemoteSessionRefusal, CreateSessionTarget, ExecuteCreateSession,
        ExecuteCreateSessionReply, RemoteCreateCreator, RemoteProviderEndpoint,
        RemoteSessionAccess, is_forbidden_remote_mode,
    },
};
use collaboration_protocol::{
    ConversationCreateRequest, EndpointRef, OperationId, ProviderIdentity, ProviderRequestedPolicy,
    ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess, SessionRef,
};
use fleet_identity_protocol::{EndSessionTarget, HarnessKind, RouterEndCause, SessionCreateGrant};
use switchboard_message_system::{
    RegisteredWorkLink, remote_create_port::RemoteCreateExecutionPort,
};
use switchboard_session_store_contracts::ProviderRegistrationState;
use workspace_ids::{CentralSessionId, WorkspaceId};

use crate::{
    AdmittedProviderStart, PreparedRegistration, ProviderSessionRegistration,
    ProviderStartAuthority, RegistrationFailure, attachment_uses_link,
    registration_state::OpenBindingFailure,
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

/// Local target runtime resolved on Mac B when executing an incoming `CallMac(CreateSession)`.
pub struct RemoteCreateRuntimeTarget {
    pub registrar: ProviderSessionRegistration,
    pub endpoint: EndpointRef,
}

/// Resolves the active local `ProviderSessionRegistration` and local `EndpointRef` for
/// incoming `CallMac(CreateSession)` execution.
pub type LookupRemoteCreateRuntime =
    Arc<dyn Fn(HarnessKind) -> Option<RemoteCreateRuntimeTarget> + Send + Sync>;

/// Builds a [`RemoteCreateExecutionPort`] that validates incoming `CallMac(CreateSession)`
/// requests, admits them through `ProviderSessionRegistration::admit_central_grant_start`,
/// runs the Host's admitted create callback, and returns `{ session, central_session_id }`.
#[must_use]
pub fn remote_create_executor(
    lookup: LookupRemoteCreateRuntime,
    run_admitted: RunAdmittedRemoteCreate,
) -> Arc<dyn RemoteCreateExecutionPort> {
    remote_create_with_operations(lookup, run_admitted, None)
}

pub fn remote_create_with_operations(
    lookup: LookupRemoteCreateRuntime,
    run_admitted: RunAdmittedRemoteCreate,
    operations: Option<
        Arc<dyn switchboard_message_system::remote_session_ops_port::RemoteSessionOpsPort>,
    >,
) -> Arc<dyn RemoteCreateExecutionPort> {
    Arc::new(CentralGrantCreateExecutor {
        operations,
        lookup,
        run_admitted,
        in_flight: Arc::default(),
    })
}

struct CentralGrantCreateExecutor {
    operations:
        Option<Arc<dyn switchboard_message_system::remote_session_ops_port::RemoteSessionOpsPort>>,
    in_flight: Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>,
    lookup: LookupRemoteCreateRuntime,
    run_admitted: RunAdmittedRemoteCreate,
}

impl RemoteCreateExecutionPort for CentralGrantCreateExecutor {
    fn session_operations(
        &self,
    ) -> Option<Arc<dyn switchboard_message_system::remote_session_ops_port::RemoteSessionOpsPort>>
    {
        self.operations.clone()
    }

    fn execute_create_session(
        &self,
        target: CreateSessionTarget,
        request: ExecuteCreateSession,
    ) -> Pin<Box<dyn Future<Output = ExecuteCreateSessionReply> + Send + 'static>> {
        let in_flight = Arc::clone(&self.in_flight);
        let lookup = Arc::clone(&self.lookup);
        let run_admitted = Arc::clone(&self.run_admitted);
        Box::pin(async move {
            if is_forbidden_remote_mode(&request.mode) {
                return ExecuteCreateSessionReply::Refused {
                    reason: CreateRemoteSessionRefusal::FullAccessForbidden {},
                };
            }
            let Some(RemoteCreateRuntimeTarget {
                registrar,
                endpoint,
            }) = (lookup)(request.agent_program.clone())
            else {
                return ExecuteCreateSessionReply::Refused {
                    reason: CreateRemoteSessionRefusal::UnsupportedProgram {},
                };
            };
            // Codex delegates require a local parent. A remote session may
            // still be the creator of an ordinary, parentless Codex session.
            if request.agent_program == HarnessKind::Codex
                && matches!(request.creator, RemoteCreateCreator::ParentSession { .. })
            {
                return ExecuteCreateSessionReply::Refused {
                    reason: CreateRemoteSessionRefusal::CreatorNotAllowed {},
                };
            }
            let create_request = match build_local_create_request(&endpoint, &request) {
                Ok(built) => built,
                Err(reason) => return ExecuteCreateSessionReply::Refused { reason },
            };
            if request.agent_program == HarnessKind::Codex
                && let Err(reason) =
                    crate::create_admission_policy::check_remote_codex_settings(&create_request)
            {
                return ExecuteCreateSessionReply::Refused {
                    reason: CreateRemoteSessionRefusal::execution_failed(reason),
                };
            }
            let parent = match &request.creator {
                RemoteCreateCreator::Person { .. }
                | RemoteCreateCreator::OrdinarySessionCreator { .. } => None,
                RemoteCreateCreator::ParentSession {
                    parent_central_session_id,
                } => Some(parent_central_session_id.clone()),
            };
            let Some(_claim) = DispatchClaim::new(in_flight, request.operation_id.clone()) else {
                return ExecuteCreateSessionReply::Refused {
                    reason: CreateRemoteSessionRefusal::CreatorNotAllowed {},
                };
            };
            let session_creator = match &request.creator {
                RemoteCreateCreator::OrdinarySessionCreator {
                    creator_central_session_id,
                } => Some(creator_central_session_id.clone()),
                RemoteCreateCreator::ParentSession { .. } | RemoteCreateCreator::Person { .. } => {
                    None
                }
            };
            let authority = match request.creator {
                RemoteCreateCreator::OrdinarySessionCreator {
                    creator_central_session_id,
                } => fleet_identity_protocol::StartAuthority::SessionOrdinaryGrant {
                    grant: request.grant.clone(),
                    creator: creator_central_session_id,
                },
                RemoteCreateCreator::Person { person_id } => {
                    fleet_identity_protocol::StartAuthority::OwnerGrant {
                        grant: request.grant.clone(),
                        person_id,
                    }
                }
                RemoteCreateCreator::ParentSession {
                    parent_central_session_id,
                } => fleet_identity_protocol::StartAuthority::ParentGrant {
                    grant: request.grant.clone(),
                    parent: parent_central_session_id,
                },
            };
            let Ok(execution) = crate::provider_start_facts::execution_for_start(&create_request)
            else {
                return ExecuteCreateSessionReply::Refused {
                    reason: CreateRemoteSessionRefusal::CreatorNotAllowed {},
                };
            };
            let check = fleet_identity_protocol::CheckSessionStartEligibility {
                execution: execution.clone(),
                authority,
                agent_program: request.agent_program.clone(),
                workspace_id: request.workspace_id.clone(),
            };
            let admitted = match registrar.admit_central_grant_start(
                create_request,
                request.grant,
                request.workspace_id,
                parent,
                session_creator,
                execution,
            ) {
                Ok(admitted) => admitted,
                Err(error) => {
                    return ExecuteCreateSessionReply::Refused {
                        reason: remote_start_denial(error),
                    };
                }
            };
            let enrollment = admitted.link.enrollment();
            if target.machine_id != enrollment.machine_id
                || target.enrollment_id != enrollment.enrollment_id
                || target.organization_id != enrollment.organization_id
            {
                return ExecuteCreateSessionReply::Refused {
                    reason: CreateRemoteSessionRefusal::CallerMismatch {},
                };
            }
            if let Err(error) = registrar.check_start(&admitted.link, check).await {
                return ExecuteCreateSessionReply::Refused {
                    reason: remote_start_denial(error),
                };
            }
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
            let provider_endpoint = RemoteProviderEndpoint {
                service_id: String::from(session_ref.endpoint.service_id),
                endpoint_id: String::from(session_ref.endpoint.endpoint_id),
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
                provider_endpoint,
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
    // Record remote Central creators as non-session attributions rather than synthetic
    // local Mac sessions so they can never be claimed by a local session caller under D76.
    // A signed-in Person is recorded as that Sign-in Person (`central-person:<id>`), never as
    // this Mac's configured Owner (`data-and-access-spec` DA-R5). Cross-Mac Parent->Mac B
    // settings RPC is out of scope for Slice 1c+2a; remote Parent creators stay non-session
    // `central-parent:<id>` attributions. Model TCP refuses a claim to either under D76.
    let actor_label = match &request.creator {
        RemoteCreateCreator::OrdinarySessionCreator {
            creator_central_session_id,
        } => format!("central-session:{}", creator_central_session_id.as_str()),
        RemoteCreateCreator::Person { person_id } => {
            format!("central-person:{}", person_id.as_str())
        }
        RemoteCreateCreator::ParentSession {
            parent_central_session_id,
        } => format!("central-parent:{}", parent_central_session_id.as_str()),
    };
    let actor = ProviderIdentity::try_human(actor_label).map_err(|_| {
        CreateRemoteSessionRefusal::execution_failed("invalid remote creator label")
    })?;
    let access = match request.access {
        RemoteSessionAccess::WriteRestricted => RouterAccess::WriteRestricted,
        RemoteSessionAccess::WorkspaceWrite => RouterAccess::WorkspaceWrite,
    };
    let fast = request.fast.clone();
    Ok(ConversationCreateRequest {
        session_kind: Some(match request.creator {
            RemoteCreateCreator::ParentSession { .. } => {
                collaboration_protocol::RequestedSessionKind::Delegate
            }
            _ => collaboration_protocol::RequestedSessionKind::Ordinary,
        }),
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
        target_machine_id: None,
        full_access_approval_id: None,
    })
}

impl ProviderSessionRegistration {
    /// Admits one remote provider session start authorized by a single-use Central grant
    /// delivered over `CallMac(CreateSession)`.
    fn admit_central_grant_start(
        &self,
        request: ConversationCreateRequest,
        grant: SessionCreateGrant,
        workspace: WorkspaceId,
        parent: Option<CentralSessionId>,
        session_creator: Option<CentralSessionId>,
        execution: fleet_identity_protocol::SessionStartExecution,
    ) -> Result<AdmittedProviderStart, RegistrationFailure> {
        self.admit_exact_start(
            request,
            ProviderStartAuthority::CentralGrant {
                grant,
                workspace,
                parent,
                session_creator,
                execution,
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
        if state.is_none() {
            // An admitted interactive parent proves itself from `credentials.sqlite`.
            let facts = self
                .interactive_sessions()
                .creator_facts(&link, session)
                .await?
                .ok_or(RegistrationFailure::Authority)?;
            return Ok((
                link,
                SessionRequestProof {
                    central_session_id: facts.central_session_id,
                    secret: facts.secret,
                },
            ));
        }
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
            Err(OpenBindingFailure::Transient(failure)) => return Err(failure),
            Err(OpenBindingFailure::Permanent(failure)) => {
                let _ended = self
                    .end(
                        &link,
                        session,
                        &attachment,
                        EndSessionTarget::CentralId {
                            session_id: binding.central_session_id,
                            attachment_generation:
                                fleet_identity_protocol::AttachmentGeneration::INITIAL,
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
}

#[cfg(test)]
#[path = "remote_create_registration_test.rs"]
mod tests;

type InFlightStarts = Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>;
struct DispatchClaim(InFlightStarts, String);
impl DispatchClaim {
    fn new(active: InFlightStarts, operation: String) -> Option<Self> {
        let won = active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(operation.clone());
        won.then(|| Self(active, operation))
    }
}
impl Drop for DispatchClaim {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.1);
    }
}
fn remote_start_denial(error: RegistrationFailure) -> CreateRemoteSessionRefusal {
    use fleet_identity_protocol::RegisterSessionRefusal as Denial;
    match error {
        RegistrationFailure::Refused(Denial::MachineOwnerNotMember {}) => {
            CreateRemoteSessionRefusal::MachineOwnerNotMember {}
        }
        RegistrationFailure::Refused(Denial::CrossWorkspaceDelegateDenied {}) => {
            CreateRemoteSessionRefusal::CrossWorkspaceDelegateDenied {}
        }
        RegistrationFailure::Refused(Denial::WorkspaceNotAllowed {}) => {
            CreateRemoteSessionRefusal::WorkspaceNotAllowed {}
        }
        RegistrationFailure::Refused(Denial::WorkspaceNotFound {}) => {
            CreateRemoteSessionRefusal::WorkspaceNotFound {}
        }
        RegistrationFailure::Refused(Denial::WorkspaceNotActive {}) => {
            CreateRemoteSessionRefusal::WorkspaceNotActive {}
        }
        RegistrationFailure::LinkChanged => CreateRemoteSessionRefusal::MachineOffline {},
        _ => CreateRemoteSessionRefusal::CreatorNotAllowed {},
    }
}
