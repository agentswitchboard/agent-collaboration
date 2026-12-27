//! Test-only construction of complete collaboration applications.
use collaboration_protocol::{EndpointDescription, UuidIdentity};
use collaboration_runtime::EndpointDirectory;

#[derive(Clone)]
pub struct ApplicationFixture {
    pub(crate) service_id: UuidIdentity,
    pub(crate) installation_peer: Option<collaboration_protocol::InstallationPeerId>,
    pub(crate) machine_identity: collaboration_contracts::MachineIdentity,
    pub(crate) service_epoch: UuidIdentity,
    pub(crate) directory: EndpointDirectory,
    clock: Option<std::sync::Arc<dyn router_clock::RuntimeClock>>,
    pub(crate) native_backend: Option<collaboration_runtime::NativeControlBackend>,
    codex_servers: Option<std::sync::Arc<dyn collaboration_runtime::CodexBackendDirectory>>,
    pub(crate) provider_operations: Option<
        std::sync::Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
    >,
    live_hub: Option<std::sync::Arc<switchboard_session_events::ProviderSessionEventHub>>,
    pub(crate) provider_session_hub:
        Option<std::sync::Arc<dyn collaboration_contracts::SessionEventHub>>,
    pub(crate) claude_code_sessions:
        Option<std::sync::Arc<claude_code_peer_messaging::ClaudeCodeSessionRegistry>>,
    pub(crate) claude_background_jobs:
        Option<std::sync::Arc<claude_code_peer_messaging::NativeClaudeJobReader>>,
    pub(crate) codex_conversation_recorder:
        Option<std::sync::Arc<collaboration_runtime::CodexConversationOperationRecorder>>,
    pub(crate) provider_conversations:
        Option<std::sync::Arc<dyn collaboration_contracts::ProviderConversationBackend>>,
}
impl ApplicationFixture {
    #[must_use]
    pub fn with_clock(mut self, clock: std::sync::Arc<dyn router_clock::RuntimeClock>) -> Self {
        self.clock = Some(clock);
        self
    }

    #[must_use]
    pub fn clock_for_fixture(&mut self) -> std::sync::Arc<dyn router_clock::RuntimeClock> {
        self.clock
            .get_or_insert_with(|| std::sync::Arc::new(router_clock::SystemRuntimeClock::new()))
            .clone()
    }

    pub fn with_installation_peer(
        mut self,
        peer: collaboration_protocol::InstallationPeerId,
    ) -> Result<Self, String> {
        if self
            .installation_peer
            .as_ref()
            .is_some_and(|existing| existing != &peer)
        {
            return Err("installation peer is already configured with a different identity".into());
        }
        self.installation_peer = Some(peer);
        Ok(self)
    }

    #[must_use]
    pub fn installation_peer(&self) -> Option<collaboration_protocol::InstallationPeerId> {
        self.installation_peer.clone()
    }

    pub fn with_machine_identity(
        mut self,
        machine_identity: collaboration_contracts::MachineIdentity,
    ) -> Result<Self, String> {
        if machine_identity.service_id() != &self.service_id {
            return Err("machine identity belongs to another service".into());
        }
        self.machine_identity = machine_identity;
        Ok(self)
    }

    pub fn with_provider_operation_store(
        mut self,
        store: std::sync::Arc<
            tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>,
        >,
    ) -> Self {
        self.provider_operations = Some(store);
        self
    }

    #[must_use]
    pub fn with_live_provider_hub(
        mut self,
        live: std::sync::Arc<switchboard_session_events::ProviderSessionEventHub>,
        joined: std::sync::Arc<crate::JoinedSessionEventHub>,
    ) -> Self {
        self.live_hub = Some(live);
        self.with_provider_session_hub(joined)
    }

    #[must_use]
    pub fn with_provider_session_hub(
        mut self,
        hub: std::sync::Arc<dyn collaboration_contracts::SessionEventHub>,
    ) -> Self {
        self.provider_session_hub = Some(hub);
        self
    }

    #[must_use]
    pub fn with_claude_code_sessions(
        mut self,
        registry: std::sync::Arc<claude_code_peer_messaging::ClaudeCodeSessionRegistry>,
    ) -> Self {
        self.claude_code_sessions = Some(registry);
        self
    }

    #[must_use]
    pub fn with_claude_background_jobs(
        mut self,
        reader: std::sync::Arc<claude_code_peer_messaging::NativeClaudeJobReader>,
    ) -> Self {
        self.claude_background_jobs = Some(reader);
        self
    }

    pub fn with_codex_conversation_recorder(
        mut self,
        recorder: std::sync::Arc<collaboration_runtime::CodexConversationOperationRecorder>,
    ) -> Self {
        self.codex_conversation_recorder = Some(recorder);
        self
    }

    pub fn with_provider_conversation_backend(
        mut self,
        backend: std::sync::Arc<dyn collaboration_contracts::ProviderConversationBackend>,
    ) -> Self {
        self.provider_conversations = Some(backend);
        self
    }

    pub fn with_native_backend(
        mut self,
        backend: collaboration_runtime::NativeControlBackend,
    ) -> Result<Self, String> {
        if backend.endpoint.service_id != self.service_id {
            return Err("native backend belongs to another service".into());
        }
        self.native_backend = Some(backend);
        Ok(self)
    }

    /// Session control over several Codex servers. The loaded list stays on the shared one.
    #[must_use]
    pub fn with_codex_servers(
        mut self,
        servers: std::sync::Arc<dyn collaboration_runtime::CodexBackendDirectory>,
    ) -> Self {
        self.native_backend = Some(servers.shared().clone());
        self.codex_servers = Some(servers);
        self
    }

    /// Registers a bounded inventory without inferring endpoint liveness.
    pub fn with_endpoints(self, endpoints: Vec<EndpointDescription>) -> Result<Self, String> {
        self.directory
            .publish_inventory(endpoints)
            .map_err(|error| error.to_string())?;
        Ok(self)
    }

    #[must_use]
    pub fn endpoint_directory(&self) -> EndpointDirectory {
        self.directory.clone()
    }

    pub fn new(service_id: &str, service_epoch: &str) -> Result<Self, String> {
        let service_id =
            UuidIdentity::try_from(service_id.to_owned()).map_err(|error| error.to_string())?;
        let machine_identity =
            collaboration_contracts::MachineIdentity::new(service_id.clone(), None)
                .map_err(|error| error.to_string())?;
        Ok(Self {
            service_id: service_id.clone(),
            installation_peer: None,
            machine_identity,
            service_epoch: UuidIdentity::try_from(service_epoch.to_owned())
                .map_err(|error| error.to_string())?,
            native_backend: None,
            codex_servers: None,
            provider_operations: None,
            provider_session_hub: None,
            live_hub: None,
            claude_code_sessions: None,
            claude_background_jobs: None,
            codex_conversation_recorder: None,
            provider_conversations: None,
            directory: EndpointDirectory::new(service_id),
            clock: None,
        })
    }
}

impl ApplicationFixture {
    #[expect(
        clippy::expect_used,
        reason = "This test-only builder validates these values when they are configured."
    )]
    pub fn router_identity(&self) -> collaboration_contracts::RouterIdentity {
        collaboration_contracts::RouterIdentity::new(
            self.service_id.clone(),
            self.service_epoch.clone(),
            self.installation_peer.clone(),
            self.machine_identity.clone(),
        )
        .expect("validated fixture identity")
    }
    #[must_use]
    pub fn build(self) -> crate::CollaborationApplication {
        let native_control = crate::collaboration_application::NativeSessionControl::new(
            self.router_identity(),
            self.directory.clone(),
            self.codex_servers
                .clone()
                .or_else(|| self.native_backend.clone().map(Into::into)),
            // As in the Host, the Codex recorder also keeps create-time mode reports.
            self.codex_conversation_recorder.clone().map(|recorder| {
                recorder as std::sync::Arc<dyn collaboration_runtime::CodexPermissionModes>
            }),
        );
        let codex_inventory = crate::CodexSessionInventory::new(
            self.router_identity(),
            self.directory.clone(),
            self.codex_servers
                .clone()
                .or_else(|| self.native_backend.clone().map(Into::into)),
        );
        let provider_inventory = crate::ProviderSessionInventory::new(
            self.router_identity(),
            self.directory.clone(),
            self.provider_operations.clone().map(|store| {
                std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(store))
                    as std::sync::Arc<dyn switchboard_session_store_contracts::SessionStoreReadPort>
            }),
            self.live_hub.clone(),
            self.claude_code_sessions.clone(),
            self.claude_background_jobs.clone(),
        );
        let sessions = crate::collaboration_application::SessionOperations::new(
            self.router_identity(),
            self.directory.clone(),
            native_control,
            codex_inventory,
            provider_inventory,
        );
        let conversations = crate::collaboration_application::ConversationOperations::new(
            self.router_identity(),
            self.provider_conversations.clone(),
            self.provider_operations.clone(),
            self.codex_conversation_recorder.clone(),
            self.directory.clone(),
        );
        let observation = crate::collaboration_application::ObservationOperations::new(
            self.router_identity(),
            self.provider_session_hub.clone(),
            self.directory.clone(),
            self.clock
                .clone()
                .unwrap_or_else(|| std::sync::Arc::new(router_clock::SystemRuntimeClock::new())),
        );
        crate::CollaborationApplication::new(
            self.router_identity(),
            conversations,
            observation,
            sessions,
        )
    }
}
