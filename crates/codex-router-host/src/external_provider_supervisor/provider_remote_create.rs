//! Thin Host wiring for cross-Mac session creation (Target Mac `CallMac(CreateSession)`
//! and Calling Mac `CentralCall::CreateSession` forwarding).

use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

use collaboration_contracts::{AuthenticatedSessionCreator, ProviderConversationBackend};
use collaboration_protocol::{
    ConversationCreateOutcome, ConversationCreateRequest, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, EndpointRef,
    PositiveSeconds, ProviderKind, ProviderOperationEffect, WorkspaceId,
};
use switchboard_message_system::{
    remote_create_port::RemoteCreateExecutionPort, remote_session_ops_port::RemoteSessionOpsPort,
};
use switchboard_session_registration::{
    HarnessKind, ProviderSessionRegistration, RemoteCreateRefusal, RemoteCreateRuntimeTarget,
    RunAdmittedRemoteCreate, remote_create_execution_failed,
};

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
        codex: Option<(EndpointRef, RunAdmittedRemoteCreate)>,
        registration: Arc<OnceLock<ProviderSessionRegistration>>,
        operations: Option<Arc<dyn RemoteSessionOpsPort>>,
    ) -> Arc<dyn RemoteCreateExecutionPort> {
        let lookup = providers.clone();
        let find = move |kind| lookup.as_ref()?.endpoint_for_provider(kind);
        let native = find(ProviderKind::Codex);
        let has_native_codex = native.is_some();
        let codex_endpoint =
            native.or_else(|| codex.as_ref().map(|(endpoint, _)| endpoint.clone()));
        let codex_target = codex_endpoint.clone();
        switchboard_session_registration::remote_create_with_operations(
            Arc::new(move |harness| {
                let endpoint = match harness {
                    HarnessKind::Codex => codex_endpoint.clone()?,
                    HarnessKind::Claude => find(ProviderKind::ClaudeCode)?,
                    HarnessKind::Cursor => find(ProviderKind::Cursor)?,
                    HarnessKind::Antigravity => find(ProviderKind::Antigravity)?,
                };
                Some(RemoteCreateRuntimeTarget {
                    registrar: registration.get()?.clone(),
                    endpoint,
                })
            }),
            Arc::new(move |admitted| {
                let endpoint = &admitted.request().endpoint;
                // The first prompt must use the connection that holds the empty thread.
                if codex_target.as_ref() == Some(endpoint)
                    && !(has_native_codex && admitted.is_person_create())
                {
                    return match &codex {
                        Some((legacy, run)) if legacy == endpoint => run(admitted),
                        _ => Box::pin(async { Err(RemoteCreateRefusal::UnsupportedProgram {}) }),
                    };
                }
                let supervisor = providers.clone();
                Box::pin(async move {
                    let supervisor =
                        supervisor.ok_or(RemoteCreateRefusal::UnsupportedProgram {})?;
                    let operation_id = admitted.operation_id().clone();
                    supervisor
                        .create_admitted(admitted)
                        .await
                        .map_err(|error| map_local_failure(&error))?;
                    let timeout_seconds = PositiveSeconds::try_from(REMOTE_CREATE_WAIT_SECONDS)
                        .map_err(|_| {
                            remote_create_execution_failed("invalid remote create wait timeout")
                        })?;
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
                        _ => Err(remote_create_execution_failed(
                            "remote provider create did not settle with a live target session",
                        )),
                    }
                })
            }),
            operations,
        )
    }
}

#[cfg(any(test, feature = "test-support"))]
mod registration_test_support;

fn map_local_failure(
    error: &collaboration_protocol::ConversationOperationFailure,
) -> RemoteCreateRefusal {
    // Full-access modes are rejected at the machine boundary. A diagnostic
    // from a provider after launch cannot establish a zero-effect refusal.
    use ConversationOperationFailureKind as Kind;
    match (&error.effect, &error.kind) {
        (ProviderOperationEffect::None, Kind::MachineOwnerNotMember) => {
            RemoteCreateRefusal::MachineOwnerNotMember {}
        }
        (ProviderOperationEffect::None, Kind::CreatorNotAllowed) => {
            RemoteCreateRefusal::CreatorNotAllowed {}
        }
        (ProviderOperationEffect::None, Kind::CrossWorkspaceDelegateDenied) => {
            RemoteCreateRefusal::CrossWorkspaceDelegateDenied {}
        }
        _ => remote_create_execution_failed(
            "Remote creation failed. Reconcile the original operation on the target Mac.",
        ),
    }
}
