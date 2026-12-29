//! Wire `CollaborationApplication` from composed Host ports.

use collaboration_contracts::AuthenticatedSessionCreator;
use collaboration_protocol::remote_sessions::{
    ListWorkspaceSessionsReply, RemoteControlResult, RemotePromptInput, RemotePromptResult,
    RemoteSessionAction, RemoteSessionError, WorkspaceSessionsInput,
};
use std::sync::Arc;

use collaboration_contracts::{ProviderConversationBackend, RouterIdentity, SessionEventHub};
use collaboration_runtime::{
    CodexBackendDirectory, CodexBackendUse, CodexConversationOperationRecorder,
    CodexPermissionModes, EndpointDirectory,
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
    pub managed: bool,
    pub registration: super::managed_codex_composition::RegistrationSlot,
    pub holder: Arc<collaboration_runtime::UnmaterializedThreadHolder>,
    pub codex_acp_path: collaboration_protocol::NonEmptyText,
    pub identity: RouterIdentity,
    pub endpoint_directory: EndpointDirectory,
    pub codex_servers: Arc<dyn CodexBackendDirectory>,
    pub codex_recorder: Option<Arc<CodexConversationOperationRecorder>>,
    pub provider_supervisor: Option<Arc<crate::ExternalProviderSupervisor>>,
    pub provider_store: Option<Arc<Mutex<ProviderOperationStore>>>,
    pub provider_session_hub: Option<Arc<ProviderSessionEventHub>>,
    pub claude_code_sessions: Arc<claude_code_peer_messaging::ClaudeCodeSessionRegistry>,
    pub claude_background_jobs: Arc<claude_code_peer_messaging::NativeClaudeJobReader>,
    pub clock: Arc<dyn RuntimeClock>,
}

pub(crate) fn saved_session_control(
    registration: super::managed_codex_composition::RegistrationSlot,
    holder: Arc<collaboration_runtime::UnmaterializedThreadHolder>,
    codex_acp_path: NonEmptyText,
    codex: impl Into<Arc<dyn CodexBackendDirectory>>,
    supervisor: Option<&crate::ExternalProviderSupervisor>,
    hub: Option<Arc<ProviderSessionEventHub>>,
    clock: Arc<dyn RuntimeClock>,
) -> collaboration_service::collaboration_application::SavedSessionControl {
    use codex_acp_adapter::UnmaterializedBindingStore as _;
    use collaboration_service::collaboration_application::{
        SavedProviderClose, SavedSessionControl,
    };
    SavedSessionControl {
        tasks: holder.host_tasks(),
        clock,
        port: Arc::new(SessionControlAdapter {
            registration,
            holder,
            codex_acp_path,
            codex: codex.into(),
        }),
        close_provider: supervisor.map(|provider| {
            Arc::new(provider.reversible_close_callback()) as Arc<SavedProviderClose>
        }),
        hub,
    }
}

pub(super) fn compose_collaboration_application(
    inputs: CollaborationApplicationInputs,
) -> CollaborationApplication {
    let control = saved_session_control(
        inputs.registration,
        inputs.holder,
        inputs.codex_acp_path,
        inputs.codex_servers.clone(),
        inputs.provider_supervisor.as_deref(),
        inputs.provider_session_hub.clone(),
        inputs.clock.clone(),
    );
    let native_control = NativeSessionControl::new(
        inputs.identity.clone(),
        inputs.endpoint_directory.clone(),
        Some(inputs.codex_servers.clone()),
        inputs
            .codex_recorder
            .clone()
            .map(|recorder| recorder as Arc<dyn CodexPermissionModes>),
    );
    let codex_inventory = CodexSessionInventory::new(
        inputs.identity.clone(),
        inputs.endpoint_directory.clone(),
        Some(inputs.codex_servers.clone()),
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
        inputs
            .provider_supervisor
            .map(|provider| provider as Arc<dyn ProviderConversationBackend>),
        inputs.provider_store,
        inputs.codex_recorder,
        inputs.endpoint_directory.clone(),
    );
    let conversations = if inputs.managed {
        conversations.with_saved_session_control(control)
    } else {
        conversations
    };
    let observation = ObservationOperations::new(
        inputs.identity.clone(),
        events,
        inputs.endpoint_directory,
        inputs.clock,
    );
    CollaborationApplication::new(inputs.identity, conversations, observation, sessions)
}

use collaboration_protocol::{
    CodexGeneration, NonEmptyText, OperationId, ProviderIdentity, SessionRef,
};
use collaboration_service::collaboration_application::{
    SavedSessionChange, SavedSessionControlPort,
};
struct SessionControlAdapter {
    registration: super::managed_codex_composition::RegistrationSlot,
    holder: Arc<collaboration_runtime::UnmaterializedThreadHolder>,
    codex_acp_path: NonEmptyText,
    codex: Arc<dyn CodexBackendDirectory>,
}

impl SavedSessionControlPort for SessionControlAdapter {
    fn remote_start(
        &self,
        request: collaboration_protocol::ConversationCreateRequest,
        creator: AuthenticatedSessionCreator,
        workspace: Option<collaboration_protocol::WorkspaceId>,
        timeout: std::time::Duration,
    ) -> Option<
        collaboration_contracts::ProviderConversationFuture<
            '_,
            collaboration_protocol::ConversationCreateOutcome,
        >,
    > {
        let registration = self.registration.get()?;
        Some(Box::pin(async move {
            registration
                .submit_remote_create_from_session(&request, creator.session(), workspace, timeout)
                .await
        }))
    }

    fn workspace_sessions_list(
        &self,
        caller: AuthenticatedSessionCreator,
        input: WorkspaceSessionsInput,
    ) -> futures_util::future::BoxFuture<'_, Result<ListWorkspaceSessionsReply, RemoteSessionError>>
    {
        Box::pin(async move {
            self.registration
                .get()
                .ok_or(RemoteSessionError::Unavailable)?
                .workspace_sessions_list(caller.session(), input)
                .await
        })
    }
    fn control_remote_session(
        &self,
        caller: AuthenticatedSessionCreator,
        target: workspace_ids::SessionRef,
        action: RemoteSessionAction,
    ) -> futures_util::future::BoxFuture<'_, Result<RemoteControlResult, RemoteSessionError>> {
        Box::pin(async move {
            self.registration
                .get()
                .ok_or(RemoteSessionError::Unavailable)?
                .control_remote_session(caller.session(), target, action)
                .await
        })
    }
    fn prompt_remote_session(
        &self,
        caller: AuthenticatedSessionCreator,
        input: RemotePromptInput,
        timeout: std::time::Duration,
    ) -> futures_util::future::BoxFuture<'_, Result<RemotePromptResult, RemoteSessionError>> {
        Box::pin(async move {
            self.registration
                .get()
                .ok_or(RemoteSessionError::Unavailable)?
                .prompt_remote_session(caller.session(), input, timeout)
                .await
        })
    }
    fn require_open<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> futures_util::future::BoxFuture<
        'a,
        Result<(), collaboration_protocol::ConversationOperationFailureKind>,
    > {
        Box::pin(async move {
            use switchboard_session_registration::SessionCloseReopenError as Error;
            let Some(registrar) = self.registration.get() else {
                return Err(collaboration_protocol::ConversationOperationFailureKind::Unavailable);
            };
            registrar
                .require_open_session(target)
                .await
                .map_err(Error::operation_kind)
        })
    }

    fn codex_binding<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> futures_util::future::BoxFuture<'a, Option<(CodexGeneration, NonEmptyText)>> {
        Box::pin(async move {
            if target.endpoint != self.codex.shared().endpoint
                || !self.holder.session_presence().contains(&target.session_id)
            {
                return None;
            }
            let server = self.codex.for_session(target, CodexBackendUse::Observe);
            let admission = server.await.ok()?.gate.acquire().ok()?;
            Some((admission.generation().clone(), self.codex_acp_path.clone()))
        })
    }
    fn release(&self, target: &SessionRef) {
        super::managed_codex_composition::codex_release(&self.holder)(target);
    }
    fn change(
        &self,
        change: SavedSessionChange,
        operation: OperationId,
        target: SessionRef,
        actor: ProviderIdentity,
    ) -> collaboration_contracts::ProviderConversationFuture<'_, ()> {
        Box::pin(async move {
            use crate::external_provider_supervisor::unavailable_failure;
            let registrar = self
                .registration
                .get()
                .ok_or_else(|| unavailable_failure(operation.clone(), Some(target.clone())))?;
            registrar
                .save_session_control(operation, &target, &actor, change.kind())
                .await
        })
    }
}
