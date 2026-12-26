use super::ExternalProviderSupervisor;
use collaboration_contracts::{
    ProviderConversationBackend, ProviderConversationFuture, ProviderSessionInspectFuture,
    ProviderSettingsFuture,
};
use collaboration_protocol::{
    ConversationCancelRequest, ConversationCloseRequest, ConversationCreateRequest,
    ConversationLoadRequest, ConversationOperationReconcileRequest,
    ConversationOperationShowRequest, ConversationOperationSnapshot,
    ConversationOperationSubmission, ConversationOperationWaitRequest,
    ConversationOperationWaitResult, ConversationPromptRequest, ConversationResumeRequest,
    EndpointRef, OperationId, ProviderBindingIdentity, ProviderSessionInspectRequest,
    ProviderSettingsAcceptRequest, ProviderSettingsSetRequest,
};
use collaboration_protocol::{ConversationReopenRequest, ProviderOperationKind, SessionRef};
use std::time::Duration;

pub(crate) enum SessionControlRequest {
    Close(ConversationCloseRequest),
    Reopen(ConversationReopenRequest),
}

impl ExternalProviderSupervisor {
    /// No worker owns this session. Use the same saved-state transition as
    /// conversation control, without launching a worker to close it.
    pub(crate) async fn save_unbound_control(
        &self,
        operation: OperationId,
        target: SessionRef,
        actor: collaboration_protocol::ProviderIdentity,
        change: collaboration_service::collaboration_application::SavedSessionChange,
    ) -> Option<Result<(), collaboration_protocol::ConversationOperationFailure>> {
        let registrar = self.services.central_start_admission.get()?.clone();
        let hub = self.services.owner_hub.clone();
        let release = self.services.release_codex.get().cloned();
        let close_provider = self.controller.reversible_close_callback();
        self.services
            .operation_tasks
            .spawn(async move {
                change
                    .save_and_publish(
                        &target,
                        registrar.save_session_control(operation, &target, &actor, change.kind()),
                        |target| {
                            if let Some(release) = release {
                                release(target);
                            }
                        },
                        Some(&close_provider),
                        Some(&hub),
                    )
                    .await
            })
            .await
            .ok()
    }

    /// Both front doors use the same admission path. The command owner also
    /// needs the registrar's answer before any subsequent harness teardown.
    pub(crate) fn submit_session_control(
        &self,
        request: SessionControlRequest,
        observed: Option<
            tokio::sync::oneshot::Sender<
                Result<(), collaboration_protocol::ConversationOperationFailure>,
            >,
        >,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        use SessionControlRequest::{Close, Reopen};
        let Some(registrar) = self.services.central_start_admission.get().cloned() else {
            return match request {
                Close(request) => self.controller.close(request),
                Reopen(request) => self.controller.reopen(request),
            };
        };
        let (operation, kind) = match &request {
            Close(request) => (
                request.operation_id.clone(),
                ProviderOperationKind::ConversationClose,
            ),
            Reopen(request) => (
                request.operation_id.clone(),
                ProviderOperationKind::ConversationReopen,
            ),
        };
        let save = move |target, actor| async move {
            let result = registrar
                .save_session_control(operation, &target, &actor, kind)
                .await;
            if let Some(observed) = observed {
                let _ = observed.send(result.clone());
            }
            result
        };
        match request {
            Close(request) => self.controller.close_with_authority(request, save),
            Reopen(request) => self.controller.reopen_with_authority(request, save),
        }
    }
}

impl ProviderConversationBackend for ExternalProviderSupervisor {
    fn create(
        &self,
        request: ConversationCreateRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        #[cfg(any(test, feature = "test-support"))]
        if self
            .allow_unregistered_create_for_test
            .load(std::sync::atomic::Ordering::Acquire)
            && self.services.central_start_admission.get().is_none()
        {
            return self.controller.create_unregistered_for_test(request);
        }
        let refused =
            switchboard_session_registration::create_admission_policy::check_unproven_create_refusal(
                request.operation_id,
                self.services.central_start_admission.get(),
            );
        Box::pin(async move { Err(refused) })
    }

    fn create_from_authenticated_session(
        &self,
        request: ConversationCreateRequest,
        creator: collaboration_contracts::AuthenticatedSessionCreator,
        workspace: Option<collaboration_protocol::WorkspaceId>,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        ExternalProviderSupervisor::create_from_authenticated_session(
            self, request, creator, workspace,
        )
    }

    fn create_remote_from_authenticated_session(
        &self,
        request: ConversationCreateRequest,
        creator: collaboration_contracts::AuthenticatedSessionCreator,
        workspace: Option<collaboration_protocol::WorkspaceId>,
        timeout: Duration,
    ) -> ProviderConversationFuture<'_, collaboration_protocol::ConversationCreateOutcome> {
        ExternalProviderSupervisor::create_remote_from_authenticated_session(
            self, request, creator, workspace, timeout,
        )
    }

    fn resume(
        &self,
        request: ConversationResumeRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        self.controller.resume(request)
    }

    fn close(
        &self,
        request: ConversationCloseRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        self.submit_session_control(SessionControlRequest::Close(request), None)
    }

    fn live_binding(&self, target: &SessionRef) -> Option<ProviderBindingIdentity> {
        self.controller.live_binding(target)
    }

    fn reopen(
        &self,
        request: ConversationReopenRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        self.submit_session_control(SessionControlRequest::Reopen(request), None)
    }

    fn inspect_session(
        &self,
        request: ProviderSessionInspectRequest,
    ) -> ProviderSessionInspectFuture<'_> {
        self.controller.inspect_session(request)
    }

    fn settings_set(&self, request: ProviderSettingsSetRequest) -> ProviderSettingsFuture<'_> {
        self.controller.settings_set(request)
    }

    fn settings_set_with_transport(
        &self,
        request: ProviderSettingsSetRequest,
        transport: collaboration_contracts::SettingsTransportAuthority,
    ) -> ProviderSettingsFuture<'_> {
        self.controller
            .settings_set_with_transport(request, transport)
    }

    fn settings_accept(
        &self,
        request: ProviderSettingsAcceptRequest,
    ) -> ProviderSettingsFuture<'_> {
        self.controller.settings_accept(request)
    }

    fn settings_accept_with_transport(
        &self,
        request: ProviderSettingsAcceptRequest,
        transport: collaboration_contracts::SettingsTransportAuthority,
    ) -> ProviderSettingsFuture<'_> {
        self.controller
            .settings_accept_with_transport(request, transport)
    }

    fn binding(&self, endpoint: &EndpointRef) -> Option<ProviderBindingIdentity> {
        self.controller.binding(endpoint)
    }

    fn lookup_existing(
        &self,
        operation_id: OperationId,
    ) -> ProviderConversationFuture<'_, Option<ConversationOperationSnapshot>> {
        self.controller.lookup_existing(operation_id)
    }

    fn load(
        &self,
        request: ConversationLoadRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        self.controller.load(request)
    }

    fn prompt(
        &self,
        request: ConversationPromptRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        self.controller.prompt(request)
    }

    fn cancel(
        &self,
        request: ConversationCancelRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        self.controller.cancel(request)
    }

    fn show(
        &self,
        request: ConversationOperationShowRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSnapshot> {
        self.controller.show(request)
    }

    fn wait(
        &self,
        request: ConversationOperationWaitRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationWaitResult> {
        self.controller.wait(request)
    }

    fn reconcile(
        &self,
        request: ConversationOperationReconcileRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSnapshot> {
        self.controller.reconcile(request)
    }
}

#[cfg(test)]
#[path = "provider_conversation_backend_test.rs"]
mod tests;

#[cfg(test)]
#[path = "managed_start_test.rs"]
mod managed_start_tests;

#[cfg(test)]
#[path = "managed_start_permission_fixture.rs"]
mod permission_fixture;

#[cfg(test)]
#[path = "managed_workspace_test.rs"]
mod managed_workspace_tests;

#[cfg(test)]
#[path = "managed_session_title_test.rs"]
mod managed_session_title_tests;

#[cfg(test)]
#[path = "managed_secret_test.rs"]
mod managed_secret_tests;

#[cfg(test)]
#[path = "session_token_at_creation_test.rs"]
mod session_token_tests;

#[cfg(test)]
#[path = "authenticated_create_intake_fixture.rs"]
mod authenticated_create_intake_fixture;

#[cfg(test)]
#[path = "authenticated_create_intake_test.rs"]
mod authenticated_create_intake_tests;

#[cfg(test)]
#[path = "daily_driver_test.rs"]
mod daily_driver_tests;
