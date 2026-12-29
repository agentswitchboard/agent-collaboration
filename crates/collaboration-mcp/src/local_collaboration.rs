//! The Router's own collaboration operations for the carrier clients the tools run in the Host.
//!
//! The conversation and observation tools run the same carrier clients the CLIs do. Inside
//! the Host those clients discover carriers and run provider operations here, in process,
//! instead of calling the API over its socket.
use collaboration_client::{
    ClientError, ConversationClientError, LocalCodexCreateFuture, LocalCollaboration, LocalFuture,
};
use collaboration_contracts::{
    AuthenticatedSessionCreator, CodexConversationCreate, CodexConversationCreateError,
};
use collaboration_protocol::{
    BoundedObservationRequest, BoundedObservationResult, CodexSessionServer,
    CodexSessionServerRequest, ConversationCancelRequest, ConversationCreateRequest,
    ConversationLoadRequest, ConversationOperationSubmission, ConversationOperationWaitRequest,
    ConversationOperationWaitResult, ConversationPromptRequest, EndpointInventory,
    ProviderRequestedPolicy, ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess,
    UuidIdentity, WorkspaceId,
};
use collaboration_service::CollaborationApplication;
use collaboration_service::collaboration_rejection::CollaborationRejection;
use std::{path::Path, time::Duration};

pub(crate) struct ApplicationCollaboration {
    application: CollaborationApplication,
    authenticated_create: Option<(AuthenticatedSessionCreator, Option<WorkspaceId>)>,
}

impl ApplicationCollaboration {
    pub(crate) fn new(application: CollaborationApplication) -> Self {
        Self {
            application,
            authenticated_create: None,
        }
    }

    pub(crate) fn for_authenticated_session_create(
        application: CollaborationApplication,
        creator: AuthenticatedSessionCreator,
        workspace: Option<WorkspaceId>,
    ) -> Self {
        Self {
            application,
            authenticated_create: Some((creator, workspace)),
        }
    }
}

/// The rejection as the client error a caller of the API would see.
fn rejected(rejection: &impl CollaborationRejection) -> ClientError {
    let published = rejection.published_rejection();
    ClientError::Rejected {
        code: published.code,
        data: published.data,
    }
}

impl LocalCollaboration for ApplicationCollaboration {
    fn service_id(&self) -> UuidIdentity {
        self.application.service_id().clone()
    }

    fn endpoints(&self) -> Result<EndpointInventory, ClientError> {
        self.application
            .sessions()
            .endpoints_list()
            .map_err(|failure| rejected(&failure))
    }

    fn codex_session_server(
        &self,
        request: CodexSessionServerRequest,
    ) -> LocalFuture<'_, CodexSessionServer> {
        Box::pin(async move {
            Ok(self
                .application
                .sessions()
                .codex_session_server(request)
                .await)
        })
    }

    fn create_codex_conversation<'a>(
        &'a self,
        request: collaboration_client::ConversationCreateRequest,
        access: RouterAccess,
        service_directory: &'a Path,
        timeout: Duration,
    ) -> Option<LocalCodexCreateFuture<'a>> {
        let port = self.application.codex_conversation_create_port();
        if port.is_none() && self.authenticated_create.is_none() {
            // Fixtures without admission use their advertised ACP peer.
            return None;
        }
        Some(Box::pin(async move {
            let port = port.ok_or_else(|| ConversationClientError::AdapterFailure {
                failure: Box::new(collaboration_client::OperationFailure {
                    kind: collaboration_client::OperationFailureKind::Unavailable,
                    service_kind: None,
                    stage: "admission".to_owned(),
                    effect: collaboration_client::OperationEffect::None,
                    message: "Central session start admission is not configured on this Host"
                        .to_owned(),
                    code: None,
                    data: None,
                }),
                target: None,
                turn_id: None,
            })?;
            let session_new =
                collaboration_client::codex_session_new_params(service_directory, &request)?;
            let working_directory = request
                .cwd
                .into_os_string()
                .into_string()
                .ok()
                .and_then(|path| ProviderWorkingDirectory::try_from(path).ok())
                .ok_or(ConversationClientError::InvalidInput(
                    "working directory must be an absolute UTF-8 path",
                ))?;
            let created_by = request
                .created_by
                .ok_or(ConversationClientError::InvalidInput(
                    "Codex create requires a Session creator",
                ))?;
            let approver = request.approver.unwrap_or_else(|| created_by.clone());
            let request = ConversationCreateRequest {
                session_kind: request.session_kind,
                operation_id: request.operation_id,
                endpoint: request.endpoint,
                generation: None,
                working_directory,
                created_by: created_by.into(),
                approver: approver.into(),
                requested_policy: ProviderRequestedPolicy { access },
                settings: Some(ProviderRequestedSettings {
                    mode: request.mode,
                    model: request.model,
                    effort: request.effort,
                    fast: None,
                }),
                work_roots: Vec::new(),
                target_machine_id: None,
                full_access_approval_id: None,
            };
            port.create(CodexConversationCreate {
                request,
                session_new,
                authority: self.authenticated_create.clone(),
                timeout,
            })
            .await
            .map_err(|error| match error {
                CodexConversationCreateError::Adapter { failure, target } => {
                    ConversationClientError::AdapterFailure {
                        failure,
                        target: target.map(Box::new),
                        turn_id: None,
                    }
                }
                CodexConversationCreateError::Admission(failure) => {
                    ConversationClientError::OperationFailure(failure)
                }
            })
        }))
    }

    fn create_provider_conversation(
        &self,
        request: ConversationCreateRequest,
    ) -> LocalFuture<'_, ConversationOperationSubmission> {
        Box::pin(async move {
            match &self.authenticated_create {
                Some((creator, workspace)) => self
                    .application
                    .conversations()
                    .conversation_create_from_authenticated_session(
                        request,
                        creator.clone(),
                        workspace.clone(),
                    )
                    .await
                    .map_err(|failure| rejected(&failure)),
                None => self
                    .application
                    .conversations()
                    .conversation_create(request)
                    .await
                    .map_err(|failure| rejected(&failure)),
            }
        })
    }

    fn load_provider_conversation(
        &self,
        request: ConversationLoadRequest,
    ) -> LocalFuture<'_, ConversationOperationSubmission> {
        Box::pin(async move {
            self.application
                .conversations()
                .conversation_load(request)
                .await
                .map_err(|failure| rejected(&failure))
        })
    }

    fn prompt_provider_conversation(
        &self,
        request: ConversationPromptRequest,
    ) -> LocalFuture<'_, ConversationOperationSubmission> {
        Box::pin(async move {
            self.application
                .conversations()
                .conversation_prompt(request)
                .await
                .map_err(|failure| rejected(&failure))
        })
    }

    fn cancel_provider_conversation_operation(
        &self,
        request: ConversationCancelRequest,
    ) -> LocalFuture<'_, ConversationOperationSubmission> {
        Box::pin(async move {
            self.application
                .conversations()
                .conversation_cancel(request)
                .await
                .map_err(|failure| rejected(&failure))
        })
    }

    fn wait_for_provider_conversation_operation(
        &self,
        request: ConversationOperationWaitRequest,
    ) -> LocalFuture<'_, ConversationOperationWaitResult> {
        Box::pin(async move {
            self.application
                .conversations()
                .operation_wait(request)
                .await
                .map_err(|failure| rejected(&failure))
        })
    }

    fn observe_provider_session(
        &self,
        request: BoundedObservationRequest,
        observed: Option<collaboration_client::ObservationEventSink>,
    ) -> LocalFuture<'_, BoundedObservationResult> {
        Box::pin(async move {
            self.application
                .observation()
                .session_observe(request, observed)
                .await
                .map_err(|failure| rejected(&failure))
        })
    }
}
