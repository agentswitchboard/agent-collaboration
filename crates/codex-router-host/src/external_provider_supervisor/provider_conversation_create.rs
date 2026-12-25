use super::{ExternalProviderSupervisor, failure};
use collaboration_contracts::{AuthenticatedSessionCreator, ProviderConversationFuture};

use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationFailureStage, ConversationOperationSubmission,
    ProviderOperationEffect, WorkspaceId,
};
#[cfg(test)]
use std::sync::Arc;
use switchboard_harness_controller::external_provider_supervisor::controller_ports::{
    BuildRecord, PreparedStart,
};
use switchboard_session_registration::{AdmittedProviderStart, PreparedRegistration};
struct RegisteredStart(PreparedRegistration);
impl PreparedStart for RegisteredStart {
    fn workspace_id(&self) -> &workspace_ids::WorkspaceId {
        self.0.workspace_id()
    }
    fn check_reuse(
        &self,
        operation: collaboration_protocol::OperationId,
    ) -> Result<(), collaboration_protocol::ConversationOperationFailure> {
        switchboard_session_registration::create_admission_policy::refuse_existing_operation_if_central_grant(operation,Some(&self.0))
    }
    fn with_record(
        self: Box<Self>,
        record: BuildRecord,
    ) -> switchboard_harness_controller::session_authority::ProviderLaunchRegistration {
        Box::new(crate::session_authority_adapters::LaunchRegistration(
            self.0.with_record(record),
        ))
    }
}
impl ExternalProviderSupervisor {
    /// Authenticated intake for a verified live parent session on this Mac.
    ///
    /// Enforces creator identity matching and full-access refusal before
    /// admitting the start through Central registration.
    pub(super) fn create_from_authenticated_session(
        &self,
        request: ConversationCreateRequest,
        creator: AuthenticatedSessionCreator,
        workspace: Option<WorkspaceId>,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        let is_full_access = request.settings.as_ref().and_then(|s|s.mode.as_deref()).is_some_and(|mode|
            self.controller.mode_policy(&request.endpoint).classify(mode)==collaboration_contracts::ModeAuthority::ApprovalPossible)
            // With an approval, the create path uses it at Central instead.
            && request.full_access_approval_id.is_none();
        let admitted =
            switchboard_session_registration::create_admission_policy::admit_authenticated_session_create(
                self.services.central_start_admission.get(),
                request,
                creator.session(),
                workspace,
                is_full_access,
                super::provider_full_access_guard::FULL_ACCESS_REFUSAL,
            );
        match admitted {
            Ok(admitted) => self.create_admitted(admitted),
            Err(refused) => Box::pin(async move { Err(refused) }),
        }
    }

    /// Internal admission yields the exact immutable create request. The
    /// public conversation DTO cannot supply this capability.
    pub(crate) fn create_admitted(
        &self,
        admitted: AdmittedProviderStart,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        Box::pin(async move {
            let operation = admitted.operation_id().clone();
            let submit = self.prepare_admitted(admitted).await.map_err(|error| {
                failure(
                    error.failure_kind(),
                    ConversationOperationFailureStage::Validation,
                    ProviderOperationEffect::None,
                    &error.diagnostic(),
                    operation,
                    None,
                )
            })?;
            submit.await
        })
    }

    async fn prepare_admitted(
        &self,
        admitted: AdmittedProviderStart,
    ) -> Result<
        ProviderConversationFuture<'_, ConversationOperationSubmission>,
        switchboard_session_registration::RegistrationFailure,
    > {
        let registrar = self
            .services
            .central_start_admission
            .get()
            .ok_or(switchboard_session_registration::RegistrationFailure::LinkChanged)?;
        let start = admitted.request();
        let policy = self.controller.mode_policy(&start.endpoint);
        if matches!(policy, collaboration_contracts::ModePolicy::Unknown) {
            return Err(switchboard_session_registration::RegistrationFailure::AgentUnavailable);
        }
        if let Some(mode) = start.settings.as_ref().and_then(|s| s.mode.as_deref())
            && policy.classify(mode) == collaboration_contracts::ModeAuthority::OwnerSocketOnly
        {
            return Err(
                switchboard_session_registration::RegistrationFailure::UnlistedMode(
                    collaboration_contracts::unlisted_mode_refusal(mode),
                ),
            );
        }
        let configured = self
            .controller
            .active_identity(&start.endpoint)
            .and_then(|identity| match &identity.runtime.provider {
                collaboration_protocol::ProviderProgram::Custom { id, name } => {
                    Some(switchboard_session_store_contracts::StoredHarness::Custom {
                        id: id.clone(),
                        name: name.clone(),
                    })
                }
                collaboration_protocol::ProviderProgram::BuiltIn(_) => None,
            });
        let (request, registration) = registrar
            .prepare_configured_start(admitted, configured)
            .await?;
        Ok(self
            .intake
            .submit(request, Box::new(RegisteredStart(registration))))
    }

    #[cfg(all(debug_assertions, feature = "test-support"))]
    pub(crate) async fn submit_face_start(
        &self,
        admitted: AdmittedProviderStart,
    ) -> Result<(), collaboration_contracts::CommandFailure> {
        use collaboration_contracts::CommandFailure;
        use switchboard_session_registration::{RegistrationFailure, WorkspaceSelectionError};
        let operation = admitted.operation_id().clone();
        let submit = self.prepare_admitted(admitted).await.map_err(|reason| {
            if let RegistrationFailure::Selection(
                WorkspaceSelectionError::Ambiguous { allowed_count, .. }
                | WorkspaceSelectionError::DefaultNotAllowed { allowed_count, .. },
            ) = &reason
            {
                return CommandFailure::WorkspaceChoice {
                    kind: reason.failure_kind(),
                    allowed_count: *allowed_count,
                    message: reason.diagnostic(),
                };
            }
            CommandFailure::ProviderOperation(Box::new(failure(
                reason.failure_kind(),
                ConversationOperationFailureStage::Validation,
                ProviderOperationEffect::None,
                &reason.diagnostic(),
                operation,
                None,
            )))
        })?;
        submit
            .await
            .map(|_| ())
            .map_err(|e| CommandFailure::ProviderOperation(Box::new(e)))
    }
}
#[cfg(test)]
#[path = "provider_conversation_create_test.rs"]
mod tests;
