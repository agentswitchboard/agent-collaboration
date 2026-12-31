//! Fixture access to the supervisor's real registration and launch paths.
use super::{Arc, ConversationCreateRequest, ProviderConversationFuture};

impl super::super::HostSupervisor {
    pub fn remote_create_with_adapter_for_test(
        self: &Arc<Self>,
        endpoint: collaboration_protocol::EndpointRef,
        run: switchboard_session_registration::RunAdmittedRemoteCreate,
    ) -> Arc<dyn switchboard_message_system::remote_create_port::RemoteCreateExecutionPort> {
        Self::compose_remote_create_executor(
            Some(self.clone()),
            Some((endpoint, run)),
            self.registration_slot(),
            None,
        )
    }

    pub fn new_with_mcp_tokens_for_test(
        bindings: Vec<crate::ExternalProviderBinding>,
        store: Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
        hub: Arc<switchboard_session_events::ProviderSessionEventHub>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        mcp_tokens: Arc<collaboration_service::SessionMcpTokenRegistry>,
    ) -> Result<Self, &'static str> {
        Self::new_with_mcp_tokens(bindings, store, Some(hub), None, clock, mcp_tokens)
    }

    pub fn set_owner_human_id_for_test(&self, owner: message_board::HumanId) {
        self.set_owner_human_id(owner);
    }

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

    pub fn create_admitted_for_test(
        &self,
        admitted: switchboard_session_registration::AdmittedProviderStart,
    ) -> ProviderConversationFuture<'_, collaboration_protocol::ConversationOperationSubmission>
    {
        self.create_admitted(admitted)
    }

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
