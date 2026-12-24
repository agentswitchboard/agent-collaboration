//! Wire `CollaborationApplication` from composed Host ports.

use std::sync::Arc;

use collaboration_contracts::{ProviderConversationBackend, RouterIdentity, SessionEventHub};
use collaboration_runtime::{
    CodexConversationOperationRecorder, CodexPermissionModes, EndpointDirectory,
    NativeControlBackend,
};
use collaboration_service::{
    CodexSessionInventory, CollaborationApplication, ProviderSessionInventory,
    collaboration_application::{
        ConversationOperations, NativeSessionControl, ObservationOperations, SessionOperations,
    },
};
use router_clock::RuntimeClock;
use switchboard_session_events::ProviderSessionEventHub;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

pub(super) struct CollaborationApplicationInputs {
    pub identity: RouterIdentity,
    pub endpoint_directory: EndpointDirectory,
    pub native_backend: NativeControlBackend,
    pub codex_recorder: Option<Arc<CodexConversationOperationRecorder>>,
    pub provider_conversations: Option<Arc<dyn ProviderConversationBackend>>,
    pub provider_store: Option<Arc<Mutex<ProviderOperationStore>>>,
    pub provider_session_hub: Option<Arc<ProviderSessionEventHub>>,
    pub claude_code_sessions: Arc<claude_code_peer_messaging::ClaudeCodeSessionRegistry>,
    pub claude_background_jobs: Arc<claude_code_peer_messaging::NativeClaudeJobReader>,
    pub clock: Arc<dyn RuntimeClock>,
}

pub(super) fn compose_collaboration_application(
    inputs: CollaborationApplicationInputs,
) -> CollaborationApplication {
    let native_control = NativeSessionControl::new(
        inputs.identity.clone(),
        inputs.endpoint_directory.clone(),
        Some(inputs.native_backend.clone()),
        inputs
            .codex_recorder
            .clone()
            .map(|recorder| recorder as Arc<dyn CodexPermissionModes>),
    );
    let codex_inventory = CodexSessionInventory::new(
        inputs.identity.clone(),
        inputs.endpoint_directory.clone(),
        Some(inputs.native_backend),
    );
    let shared = inputs.provider_store.clone().map(|store| {
        Arc::new(switchboard_session_store::SharedSessionStore::new(store))
            as Arc<dyn switchboard_session_store_contracts::SessionStoreReadPort>
    });
    let events = inputs
        .provider_session_hub
        .clone()
        .zip(shared.clone())
        .map(|(hub, store)| {
            Arc::new(collaboration_service::JoinedSessionEventHub::new(
                hub, store,
            )) as Arc<dyn SessionEventHub>
        });
    let provider_inventory = ProviderSessionInventory::new(
        inputs.identity.clone(),
        inputs.endpoint_directory.clone(),
        shared,
        inputs.provider_session_hub,
        Some(inputs.claude_code_sessions),
        Some(inputs.claude_background_jobs),
    );
    let sessions = SessionOperations::new(
        inputs.identity.clone(),
        inputs.endpoint_directory.clone(),
        native_control,
        codex_inventory,
        provider_inventory,
    );
    let conversations = ConversationOperations::new(
        inputs.identity.clone(),
        inputs.provider_conversations,
        inputs.provider_store,
        inputs.codex_recorder,
        inputs.endpoint_directory.clone(),
    );
    let observation = ObservationOperations::new(
        inputs.identity.clone(),
        events,
        inputs.endpoint_directory,
        inputs.clock,
    );
    CollaborationApplication::new(inputs.identity, conversations, observation, sessions)
}
