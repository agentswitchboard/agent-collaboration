//! Thin Host wiring for cross-Mac session creation (Target Mac `CallMac(CreateSession)`
//! and Calling Mac `CentralCall::CreateSession` forwarding).

use std::{sync::Arc, time::Duration};

use collaboration_contracts::{AuthenticatedSessionCreator, ProviderConversationBackend};
use collaboration_protocol::{
    ConversationCreateOutcome, ConversationCreateRequest, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, PositiveSeconds,
    ProviderOperationEffect, WorkspaceId,
};
use switchboard_message_system::remote_create_port::RemoteCreateExecutionPort;

use super::{ProviderConversationFuture, failure};

const REMOTE_CREATE_WAIT_SECONDS: u32 = 25;

impl super::HostSupervisor {
    /// Forwards an authenticated live Parent session's cross-Mac create request through
    /// Central `CreateSession`.
    pub(super) fn create_remote_from_authenticated_session(
        &self,
        request: ConversationCreateRequest,
        creator: AuthenticatedSessionCreator,
        workspace: Option<WorkspaceId>,
        timeout: Duration,
    ) -> ProviderConversationFuture<'_, ConversationCreateOutcome> {
        if request.created_by.session() != Some(creator.session()) {
            return Box::pin(async move {
                Err(failure(
                    ConversationOperationFailureKind::AuthenticationRequired,
                    ConversationOperationFailureStage::Validation,
                    ProviderOperationEffect::None,
                    "createdBy does not match the authenticated Hop 1 MCP session",
                    request.operation_id,
                    None,
                ))
            });
        }
        let Some(registrar) = self.services.central_start_admission.get().cloned() else {
            return Box::pin(async move {
                Err(failure(
                    ConversationOperationFailureKind::Unavailable,
                    ConversationOperationFailureStage::Validation,
                    ProviderOperationEffect::None,
                    "Central start admission is not configured on this Router",
                    request.operation_id,
                    None,
                ))
            });
        };
        Box::pin(async move {
            registrar
                .submit_remote_create_from_session(&request, creator.session(), workspace, timeout)
                .await
        })
    }

    /// Returns the `RemoteCreateExecutionPort` adapter wired into `MessageSystemEvents`
    /// so this Host can execute incoming Central `CallMac(CreateSession)` requests.
    #[must_use]
    pub fn remote_create_executor(self: &Arc<Self>) -> Arc<dyn RemoteCreateExecutionPort> {
        Self::compose_remote_create_executor(
            Some(self.clone()),
            None,
            self.registration_slot(),
            None,
        )
    }

    pub(crate) fn compose_remote_create_executor(
        providers: Option<Arc<Self>>,
        codex: Option<(
            collaboration_protocol::EndpointRef,
            switchboard_session_registration::RunAdmittedRemoteCreate,
        )>,
        registration: Arc<
            std::sync::OnceLock<switchboard_session_registration::ProviderSessionRegistration>,
        >,
        operations: Option<
            Arc<dyn switchboard_message_system::remote_session_ops_port::RemoteSessionOpsPort>,
        >,
    ) -> Arc<dyn RemoteCreateExecutionPort> {
        use collaboration_protocol::ProviderKind;
        use switchboard_session_registration::{
            HarnessKind, RemoteCreateRefusal, RemoteCreateRuntimeTarget,
        };
        let lookup_supervisor = providers.clone();
        let codex_endpoint = codex.as_ref().map(|(endpoint, _)| endpoint.clone());
        switchboard_session_registration::remote_create_with_operations(
            Arc::new(move |harness| {
                let registrar = registration.get()?.clone();
                let endpoint = match harness {
                    HarnessKind::Codex => codex_endpoint.clone()?,
                    HarnessKind::Claude => lookup_supervisor
                        .as_ref()?
                        .endpoint_for_provider(ProviderKind::ClaudeCode)?,
                    HarnessKind::Cursor => lookup_supervisor
                        .as_ref()?
                        .endpoint_for_provider(ProviderKind::Cursor)?,
                    HarnessKind::Antigravity => lookup_supervisor
                        .as_ref()?
                        .endpoint_for_provider(ProviderKind::Antigravity)?,
                };
                Some(RemoteCreateRuntimeTarget {
                    registrar,
                    endpoint,
                })
            }),
            Arc::new(move |admitted| {
                if let Some((endpoint, run)) = &codex
                    && admitted.request().endpoint == *endpoint
                {
                    return run(admitted);
                }
                let supervisor = providers.clone();
                Box::pin(async move {
                    let supervisor =
                        supervisor.ok_or(RemoteCreateRefusal::UnsupportedProgram {})?;
                    let operation_id = admitted.operation_id().clone();
                    if let Err(error) = supervisor.create_admitted(admitted).await {
                        return Err(map_local_failure(&error));
                    }
                    let Ok(timeout_seconds) = PositiveSeconds::try_from(REMOTE_CREATE_WAIT_SECONDS)
                    else {
                        return Err(
                            switchboard_session_registration::remote_create_execution_failed(
                                "invalid remote create wait timeout",
                            ),
                        );
                    };
                    let waited = supervisor
                        .wait(ConversationOperationWaitRequest {
                            operation_id,
                            timeout_seconds,
                        })
                        .await
                        .map_err(|error| map_local_failure(&error))?;
                    match waited.output {
                        ConversationOperationWaitOutput::Available {
                            settlement:
                                ConversationOperationSettlement::Created { target, .. }
                                | ConversationOperationSettlement::CreatedWithoutSettings {
                                    target, ..
                                },
                        } => Ok(target),
                        _ => Err(
                            switchboard_session_registration::remote_create_execution_failed(
                                "remote provider create did not settle with a live target session",
                            ),
                        ),
                    }
                })
            }),
            operations,
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn new_with_mcp_tokens_for_test(
        bindings: Vec<crate::ExternalProviderBinding>,
        store: Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
        hub: Arc<switchboard_session_events::ProviderSessionEventHub>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        mcp_tokens: Arc<collaboration_service::SessionMcpTokenRegistry>,
    ) -> Result<Self, &'static str> {
        Self::new_with_mcp_tokens(bindings, store, Some(hub), None, clock, mcp_tokens)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_owner_human_id_for_test(&self, owner: message_board::HumanId) {
        self.set_owner_human_id(owner);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn require_central_start_authority_for_test(
        &self,
        store: Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
        calls: switchboard_message_system::CentralWorkPort,
        custody: codex_router_secret_store::data_key_custody::KeychainDataKeyCustody,
        credentials: Arc<tokio::sync::Mutex<switchboard_credentials_store::CredentialsStore>>,
        router_root: &std::path::Path,
    ) {
        self.require_central_start_authority(store, calls, custody, credentials, router_root);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn admit_fixture_start_for_test(
        &self,
        request: ConversationCreateRequest,
        authority: switchboard_session_registration::ProviderStartAuthority,
    ) -> Result<
        switchboard_session_registration::AdmittedProviderStart,
        switchboard_session_registration::RegistrationFailure,
    > {
        self.services
            .central_start_admission
            .get()
            .ok_or(switchboard_session_registration::RegistrationFailure::LinkChanged)?
            .admit_fixture_start(request, authority)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn create_admitted_for_test(
        &self,
        admitted: switchboard_session_registration::AdmittedProviderStart,
    ) -> ProviderConversationFuture<'_, collaboration_protocol::ConversationOperationSubmission>
    {
        self.create_admitted(admitted)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_before_initial_register_for_test(
        &self,
    ) -> Option<(
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    )> {
        self.services
            .central_start_admission
            .get()
            .map(switchboard_session_registration::ProviderSessionRegistration::hold_before_initial_register_for_test)
    }
}

fn map_local_failure(
    error: &collaboration_protocol::ConversationOperationFailure,
) -> switchboard_session_registration::RemoteCreateRefusal {
    use switchboard_session_registration::RemoteCreateRefusal as Refusal;
    // Full-access modes are rejected at the machine boundary. A diagnostic
    // from a provider after launch cannot establish a zero-effect refusal.
    if error.effect == ProviderOperationEffect::None {
        match error.kind {
            ConversationOperationFailureKind::MachineOwnerNotMember => {
                return Refusal::MachineOwnerNotMember {};
            }
            ConversationOperationFailureKind::CreatorNotAllowed => {
                return Refusal::CreatorNotAllowed {};
            }
            ConversationOperationFailureKind::CrossWorkspaceDelegateDenied => {
                return Refusal::CrossWorkspaceDelegateDenied {};
            }
            _ => {}
        }
    }
    switchboard_session_registration::remote_create_execution_failed(
        "Remote creation failed. Reconcile the original operation on the target Mac.",
    )
}
