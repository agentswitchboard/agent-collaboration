//! Authenticated conversation creation, settings/inspection operations, and
//! `CollaborationRejection` projections for `ConversationOperations`.

use collaboration_contracts::{AuthenticatedSessionCreator, SettingsTransportAuthority};
use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationFailureKind, ConversationOperationSubmission,
    ProviderInspectFailure, ProviderInspectFailureKind, ProviderOperationKind,
    ProviderSessionInspectRequest, ProviderSessionInspectResult, ProviderSettingsAcceptRequest,
    ProviderSettingsFailure, ProviderSettingsFailureKind, ProviderSettingsResult,
    ProviderSettingsSetRequest, WorkspaceId,
};

use super::{
    ConversationFailure, ConversationOperations, SubmissionAdmission, SubmissionCheck,
    settings_unavailable,
};
use crate::collaboration_rejection::{
    CollaborationRejection, CollaborationRejectionReason, PublishedRejection,
};

impl ConversationOperations {
    /// Creates a provider session on behalf of a verified live parent session on this Mac.
    #[expect(clippy::result_large_err, reason = "Preserve typed failure payloads.")]
    pub async fn conversation_create_from_authenticated_session(
        &self,
        mut request: ConversationCreateRequest,
        creator: AuthenticatedSessionCreator,
        workspace: Option<WorkspaceId>,
    ) -> Result<ConversationOperationSubmission, ConversationFailure> {
        let admission = self
            .admit_submission(SubmissionCheck {
                operation_id: &request.operation_id,
                kind: ProviderOperationKind::ConversationCreate,
                target: None,
                endpoint: &request.endpoint,
                actors: [&request.created_by, &request.approver],
                expected_generation: request.generation.as_ref(),
            })
            .await?;
        let (backend, generation) = match admission {
            SubmissionAdmission::Existing(submission) => return Ok(*submission),
            SubmissionAdmission::Admitted {
                backend,
                generation,
            } => (backend, generation),
        };
        request.generation = Some(generation);
        backend
            .create_from_authenticated_session(request, creator, workspace)
            .await
            .map_err(ConversationFailure::Operation)
    }

    /// Creates a provider session on a remote Mac via Central `CreateSession` on behalf of
    /// a verified live Parent session on this Mac.
    #[expect(clippy::result_large_err, reason = "Preserve typed failure payloads.")]
    pub async fn conversation_create_remote_from_authenticated_session(
        &self,
        request: ConversationCreateRequest,
        creator: AuthenticatedSessionCreator,
        workspace: Option<WorkspaceId>,
        timeout: std::time::Duration,
    ) -> Result<collaboration_protocol::ConversationCreateOutcome, ConversationFailure> {
        if self.backend().is_none()
            && let Some(control) = &self.saved_control
        {
            let operation = request.operation_id.clone();
            let start = control
                .port
                .remote_start(request, creator, workspace, timeout)
                .ok_or_else(|| {
                    super::local_failure(super::LocalFailure::Unavailable, operation, None)
                })?;
            return start.await.map_err(ConversationFailure::Operation);
        }
        let backend = self.read_backend(&request.operation_id)?;
        backend
            .create_remote_from_authenticated_session(request, creator, workspace, timeout)
            .await
            .map_err(ConversationFailure::Operation)
    }

    /// Changes one advertised provider setting over an unauthenticated model transport.
    #[expect(clippy::result_large_err, reason = "Preserve typed failure payloads.")]
    pub async fn settings_set(
        &self,
        request: ProviderSettingsSetRequest,
    ) -> Result<ProviderSettingsResult, ProviderSettingsFailure> {
        self.settings_set_with_transport(request, SettingsTransportAuthority::ModelTcp)
            .await
    }

    /// Changes one advertised provider setting with explicit transport-level caller authority.
    #[expect(clippy::result_large_err, reason = "Preserve typed failure payloads.")]
    pub async fn settings_set_with_transport(
        &self,
        request: ProviderSettingsSetRequest,
        transport: SettingsTransportAuthority,
    ) -> Result<ProviderSettingsResult, ProviderSettingsFailure> {
        let Some(backend) = self.backend() else {
            return Err(settings_unavailable(request.target));
        };
        backend
            .settings_set_with_transport(request, transport)
            .await
    }

    /// Accepts the provider's current settings over an unauthenticated model transport.
    #[expect(clippy::result_large_err, reason = "Preserve typed failure payloads.")]
    pub async fn settings_accept(
        &self,
        request: ProviderSettingsAcceptRequest,
    ) -> Result<ProviderSettingsResult, ProviderSettingsFailure> {
        self.settings_accept_with_transport(request, SettingsTransportAuthority::ModelTcp)
            .await
    }

    /// Accepts the provider's current settings with explicit transport-level caller authority.
    #[expect(clippy::result_large_err, reason = "Preserve typed failure payloads.")]
    pub async fn settings_accept_with_transport(
        &self,
        request: ProviderSettingsAcceptRequest,
        transport: SettingsTransportAuthority,
    ) -> Result<ProviderSettingsResult, ProviderSettingsFailure> {
        let Some(backend) = self.backend() else {
            return Err(settings_unavailable(request.target));
        };
        backend
            .settings_accept_with_transport(request, transport)
            .await
    }

    /// Reads a provider session's live state.
    pub async fn provider_session_inspect(
        &self,
        request: ProviderSessionInspectRequest,
    ) -> Result<ProviderSessionInspectResult, ProviderInspectFailure> {
        let Some(backend) = self.backend() else {
            return Err(ProviderInspectFailure {
                kind: ProviderInspectFailureKind::Unavailable,
                stage: None,
                target: Some(request.target),
                message: "provider Session inspection is unavailable".into(),
            });
        };
        backend.inspect_session(request).await
    }
}

impl CollaborationRejection for ConversationFailure {
    fn rejection_reason(&self) -> Option<CollaborationRejectionReason> {
        let Self::Operation(failure) = self else {
            return None;
        };
        match failure.kind {
            ConversationOperationFailureKind::Overloaded => {
                Some(CollaborationRejectionReason::Overloaded)
            }
            ConversationOperationFailureKind::InvalidRequest
            | ConversationOperationFailureKind::InvalidSetting
            | ConversationOperationFailureKind::SettingsUnresolved
            | ConversationOperationFailureKind::UnsupportedCapability
            | ConversationOperationFailureKind::AuthenticationRequired
            | ConversationOperationFailureKind::SessionClosed
            | ConversationOperationFailureKind::SessionArchived
            | ConversationOperationFailureKind::NotAuthorized
            | ConversationOperationFailureKind::PermissionRejected
            | ConversationOperationFailureKind::Busy
            | ConversationOperationFailureKind::NotFound
            | ConversationOperationFailureKind::ProviderSessionNotFound
            | ConversationOperationFailureKind::CrossWorkspaceDelegateDenied
            | ConversationOperationFailureKind::MachineOwnerNotMember
            | ConversationOperationFailureKind::CreatorNotAllowed
            | ConversationOperationFailureKind::Ambiguous
            | ConversationOperationFailureKind::DefaultNotAllowed
            | ConversationOperationFailureKind::NoAllowedWorkspace
            | ConversationOperationFailureKind::LegacySettingsSection
            | ConversationOperationFailureKind::StaleGeneration
            | ConversationOperationFailureKind::Unavailable
            | ConversationOperationFailureKind::ProviderRejected
            | ConversationOperationFailureKind::ProtocolViolation
            | ConversationOperationFailureKind::OutcomeUnknown
            | ConversationOperationFailureKind::NoActiveTurn
            | ConversationOperationFailureKind::CannotSteer => None,
        }
    }

    fn published_rejection(&self) -> PublishedRejection {
        match self {
            Self::Operation(failure) => PublishedRejection::typed(
                PublishedRejection::OPERATION_FAILED,
                String::from(failure.message.clone()),
                failure,
            ),
            Self::InvalidStoredOperation | Self::UndescribableFailure => {
                PublishedRejection::bare(PublishedRejection::INTERNAL, self.to_string())
            }
        }
    }
}

impl CollaborationRejection for ProviderSettingsFailure {
    fn rejection_reason(&self) -> Option<CollaborationRejectionReason> {
        match self.kind {
            ProviderSettingsFailureKind::Overloaded => {
                Some(CollaborationRejectionReason::Overloaded)
            }
            ProviderSettingsFailureKind::WrongActor
            | ProviderSettingsFailureKind::NotFound
            | ProviderSettingsFailureKind::Busy
            | ProviderSettingsFailureKind::InvalidSetting
            | ProviderSettingsFailureKind::ProviderRejected
            | ProviderSettingsFailureKind::OutcomeUnknown
            | ProviderSettingsFailureKind::Unavailable => None,
        }
    }

    fn published_rejection(&self) -> PublishedRejection {
        PublishedRejection::typed(
            PublishedRejection::OPERATION_FAILED,
            self.message.clone(),
            self,
        )
    }
}

impl CollaborationRejection for ProviderInspectFailure {
    fn rejection_reason(&self) -> Option<CollaborationRejectionReason> {
        match self.kind {
            ProviderInspectFailureKind::Overloaded => {
                Some(CollaborationRejectionReason::Overloaded)
            }
            ProviderInspectFailureKind::NotFound | ProviderInspectFailureKind::Unavailable => None,
        }
    }

    fn published_rejection(&self) -> PublishedRejection {
        PublishedRejection::typed(
            PublishedRejection::OPERATION_FAILED,
            self.message.clone(),
            self,
        )
    }
}
