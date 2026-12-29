//! Connect the registration owner to native ACP launch and the Host's token registry.
use crate::codex_thread_loading::CodexThreadTools;
use crate::{
    codex_managed_workers::{CodexCreateTicket, ManagedCodexServers},
    codex_thread_loading::RouterToolsOfThread,
};
use acp_client_runtime::{McpHttpServer, McpStdioBridge};
use codex_acp_adapter::{
    CodexSessionAccess, ManagedCodexLaunch, PendingCodexBinding, RouterThreadServers,
    UnmaterializedBindingStore,
};
use collaboration_contracts::{
    CodexConversationCreate, CodexConversationCreateError, CodexConversationCreateFuture,
    CodexConversationCreatePort,
};
use collaboration_protocol::{
    AdapterOperationFailure, ConversationCreateOutcome, ConversationOperationFailure, EndpointRef,
    OperationId, SessionRef,
};
use collaboration_runtime::{
    CodexBackendDirectory, CodexBackendUse, NativeControlBackend, NativeGenerationGate,
    UnmaterializedThreadHolder,
};
use collaboration_service::{PendingCreateTokenCustody, SessionMcpTokenRegistry};
use futures_util::future::BoxFuture;
use interactive_session_token_file::ManagedSessionTokenFiles;
use std::{
    io,
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use switchboard_session_registration::{
    ProviderSessionRegistration,
    managed_codex_lifecycle::{
        ManagedCodexBearerPort, ManagedCodexFailure, ManagedCodexLaunchPort,
        ManagedCodexSessionLifecycle, PanicCleanupHandle,
    },
};
use switchboard_session_store_contracts::RecordedAccountProfileId;

pub(super) type RegistrationSlot = Arc<OnceLock<ProviderSessionRegistration>>;

pub(super) struct CodexBearers(pub Arc<SessionMcpTokenRegistry>);
impl ManagedCodexBearerPort for CodexBearers {
    type Pending = PendingCreateTokenCustody;
    fn mint_pending(
        &self,
        endpoint: EndpointRef,
        operation: OperationId,
    ) -> io::Result<(Self::Pending, PathBuf)> {
        let (credential, pending) =
            PendingCreateTokenCustody::mint_for_create(Some(&self.0), endpoint, operation)?;
        let file = credential
            .and_then(|credential| credential.stdio_token_file)
            .ok_or_else(|| io::Error::other("missing Codex stdio credential"))?;
        Ok((pending, file))
    }

    fn settle_for_activation(&self, pending: Self::Pending, target: &SessionRef) -> bool {
        pending
            .settle_for_activation(target.clone(), true)
            .is_some()
            && self.0.has_managed_token_file(target)
    }

    fn ensure_bound_if_missing(&self, target: &SessionRef) -> io::Result<Option<PathBuf>> {
        self.0.ensure_managed_token_file(target)?;
        self.0.router_session_token_file(target)
    }

    fn revoke_session(&self, target: &SessionRef) {
        self.0.revoke_session(target);
    }
}

pub(super) struct CodexAccess {
    pub service_directory: PathBuf,
    pub endpoint: EndpointRef,
    pub lifecycle: Arc<ManagedCodexSessionLifecycle<CodexBearers>>,
    pub tools: CodexThreadTools,
}

impl CodexAccess {
    pub(super) fn holder(
        lifecycle: Option<Arc<ManagedCodexSessionLifecycle<CodexBearers>>>,
        endpoint: EndpointRef,
        tools: CodexThreadTools,
        service_directory: PathBuf,
    ) -> UnmaterializedThreadHolder {
        match lifecycle {
            Some(lifecycle) => UnmaterializedThreadHolder::with_managed_access(Arc::new(Self {
                endpoint,
                lifecycle,
                tools,
                service_directory,
            })),
            None => UnmaterializedThreadHolder::new(),
        }
    }
    fn target(&self, session_id: &str) -> io::Result<SessionRef> {
        Ok(SessionRef {
            endpoint: self.endpoint.clone(),
            session_id: session_id.to_owned().try_into().map_err(io::Error::other)?,
        })
    }
}

impl CodexSessionAccess for CodexAccess {
    fn refuse_unproven(&self, operation: OperationId) -> ConversationOperationFailure {
        self.lifecycle.refuse_unproven(operation)
    }

    fn require_open<'a>(
        &'a self,
        session_id: &'a str,
    ) -> futures_util::future::BoxFuture<
        'a,
        Result<(), collaboration_protocol::ConversationOperationFailureKind>,
    > {
        Box::pin(async move {
            use collaboration_protocol::ConversationOperationFailureKind as Kind;
            use switchboard_session_registration::SessionCloseReopenError as Error;
            let target = SessionRef {
                endpoint: self.endpoint.clone(),
                session_id: session_id
                    .to_owned()
                    .try_into()
                    .map_err(|_| Kind::InvalidRequest)?,
            };
            self.lifecycle
                .require_open_session(&target)
                .await
                .map_err(Error::operation_kind)
        })
    }

    fn restore<'a>(
        &'a self,
        session_id: &'a str,
    ) -> futures_util::future::BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            let target = self.target(session_id)?;
            self.lifecycle
                .require_open_session(&target)
                .await
                .map_err(io::Error::other)?;
            self.lifecycle
                .ensure_bearer_if_registered(&target)
                .await
                .map(|_| ())
                .map_err(io::Error::other)
        })
    }

    fn thread_servers<'a>(
        &'a self,
        session_id: &'a str,
    ) -> futures_util::future::BoxFuture<'a, io::Result<Option<RouterThreadServers>>> {
        Box::pin(async move {
            let target = self.target(session_id)?;
            let Some(grant) = self.lifecycle.registered_codex_grant(&target).await? else {
                return Ok(None);
            };
            let token_file = self
                .lifecycle
                .ensure_bearer_if_registered(&target)
                .await
                .map_err(io::Error::other)?;
            let token_file = token_file
                .ok_or_else(|| io::Error::other("registered Codex session has no bearer"))?;
            let mut servers = self.tools.servers_with(&token_file).await.ok_or_else(|| {
                // No later try of this Host can succeed.
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Router stdio bridge unavailable",
                )
            })?;
            let scratch_folder = match grant.scratch_folder {
                Some(folder) => PathBuf::from(String::from(folder)),
                None => {
                    let root = self
                        .service_directory
                        .parent()
                        .ok_or_else(|| io::Error::other("service directory has no owner root"))?;
                    if session_id.contains('/') {
                        return Err(io::Error::other("invalid Codex scratch scope"));
                    }
                    let folder = codex_native_integration::router_scratch_root(root)
                        .join(format!("session-{session_id}"));
                    tokio::task::spawn_blocking(move || {
                        codex_native_integration::prepare_scratch_scope(&folder)?;
                        Ok::<_, io::Error>(folder)
                    })
                    .await
                    .map_err(io::Error::other)??
                }
            };
            servers.grant = Some(codex_acp_adapter::RouterThreadGrant {
                access: grant.access,
                working_directory: String::from(grant.working_directory).into(),
                scratch_folder,
            });
            Ok(Some(servers))
        })
    }
}

pub(super) fn codex_release(
    holder: &Arc<UnmaterializedThreadHolder>,
) -> impl Fn(&SessionRef) + Send + Sync + 'static {
    let holder = Arc::downgrade(holder);
    move |target| {
        if String::from(target.endpoint.endpoint_id.clone()) == "codex-local"
            && let Some(holder) = holder.upgrade()
        {
            holder
                .session_presence()
                .release_session(&target.session_id);
            holder.evict_codex(target);
        }
    }
}

pub(super) fn codex_retirement(
    holder: &Arc<UnmaterializedThreadHolder>,
    tokens: &Arc<SessionMcpTokenRegistry>,
    accounts: &CodexCreateAccounts,
) -> impl Fn(&SessionRef) + Send + Sync + 'static {
    let release = codex_release(holder);
    let tokens = Arc::downgrade(tokens);
    let servers = accounts
        .servers()
        .map_or_else(std::sync::Weak::new, Arc::downgrade);
    move |target| {
        if let Some(tokens) = tokens.upgrade() {
            tokens.revoke_session(target);
        }
        if let Some(servers) = servers.upgrade() {
            servers.close_session(target);
        }
        release(target);
    }
}

/// Which Codex a new session runs on.
#[derive(Clone)]
pub(super) enum CodexCreateAccounts {
    /// The owner's own, on the shared server. Accounts are off.
    Off,
    /// Accounts are on and this Mac has no owner whose accounts it could use.
    WithoutOwner,
    On(Arc<ManagedCodexServers>),
}

impl CodexCreateAccounts {
    pub(super) fn servers(&self) -> Option<&Arc<ManagedCodexServers>> {
        match self {
            Self::On(servers) => Some(servers),
            Self::Off | Self::WithoutOwner => None,
        }
    }
}

/// The tools of a session that this Router created, with the session's own credential file.
pub(super) struct RouterToolsOfCodex {
    pub lifecycle: Arc<ManagedCodexSessionLifecycle<CodexBearers>>,
    pub credentials: ManagedSessionTokenFiles,
    pub servers: Vec<McpHttpServer>,
    pub bridge: Option<McpStdioBridge>,
}

impl RouterToolsOfThread for RouterToolsOfCodex {
    fn servers<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, io::Result<serde_json::Map<String, serde_json::Value>>> {
        Box::pin(async move {
            self.lifecycle
                .ensure_bearer_if_registered(session)
                .await
                .map_err(io::Error::other)?;
            let id = String::from(session.session_id.clone());
            let credential = self.credentials.path_for(&id);
            let has_credential = tokio::fs::try_exists(&credential).await?;
            let Some(bridge) = self.bridge.as_ref().filter(|_| has_credential) else {
                return Ok(serde_json::Map::new());
            };
            let mut servers = serde_json::Map::new();
            for server in &self.servers {
                // Codex's configuration has the servers by name.
                if let serde_json::Value::Object(mut entry) =
                    server.codex_stdio(bridge, &credential)
                    && let Some(serde_json::Value::String(name)) = entry.remove("name")
                {
                    entry.insert("env".to_owned(), serde_json::json!({}));
                    servers.insert(name, serde_json::Value::Object(entry));
                }
            }
            Ok(servers)
        })
    }
}

pub(super) struct CodexCreateAdapter {
    pub accounts: CodexCreateAccounts,
    pub service_directory: PathBuf,
    pub endpoint: EndpointRef,
    pub lifecycle: Arc<ManagedCodexSessionLifecycle<CodexBearers>>,
    pub holder: Arc<UnmaterializedThreadHolder>,
    pub codex_servers: Arc<dyn collaboration_runtime::CodexBackendDirectory>,
    pub recorder: Arc<dyn codex_acp_adapter::ConversationOperationRecorder>,
    pub scopes: Arc<dyn codex_acp_adapter::ScratchScopeRegister>,
    pub tools: CodexThreadTools,
    pub clock: Arc<dyn router_clock::RuntimeClock>,
}

impl CodexConversationCreatePort for CodexCreateAdapter {
    fn create(&self, create: CodexConversationCreate) -> CodexConversationCreateFuture<'_> {
        Box::pin(async move {
            let authority = create
                .authority
                .map(|(caller, workspace)| (caller.session().clone(), workspace));
            let launch = self.launch(
                &create.request,
                create.session_new,
                codex_acp_adapter::CreateActorPolicy::LocalSessions,
            );
            self.lifecycle
                .clone()
                .create_tracked(
                    create.request,
                    authority,
                    launch,
                    &self.holder.host_tasks(),
                    self.clock.as_ref(),
                    create.timeout,
                )
                .await
                .map_err(|failure| match failure {
                    ManagedCodexFailure::Admission(error) => {
                        CodexConversationCreateError::Admission(error)
                    }
                    ManagedCodexFailure::Adapter { failure, target } => {
                        CodexConversationCreateError::Adapter { failure, target }
                    }
                })
        })
    }
}

impl CodexCreateAdapter {
    fn launch(
        &self,
        request: &collaboration_protocol::ConversationCreateRequest,
        params: serde_json::Value,
        actor_policy: codex_acp_adapter::CreateActorPolicy,
    ) -> NativeLaunch {
        NativeLaunch {
            actor_policy,
            params,
            tools: self.tools.clone(),
            accounts: self.accounts.clone(),
            codex_servers: self.codex_servers.clone(),
            codex_home: None,
            managed: None,
            launched: None,
            in_use: None,
            recorder: self.recorder.clone(),
            scopes: self.scopes.clone(),
            operation: request.operation_id.clone(),
            endpoint: request.endpoint.clone(),
            holder: self.holder.clone(),
            native: None,
        }
    }

    pub(super) async fn create_admitted(
        &self,
        admitted: switchboard_session_registration::AdmittedProviderStart,
    ) -> Result<SessionRef, switchboard_session_registration::RemoteCreateRefusal> {
        use switchboard_session_registration::remote_create_execution_failed;
        let params = collaboration_client::codex_remote_session_new_params(
            &self.service_directory,
            admitted.request(),
        )
        .map_err(|_| remote_create_execution_failed("Codex session setup failed"))?;
        let launch = self.launch(
            admitted.request(),
            params,
            codex_acp_adapter::CreateActorPolicy::AdmittedRemoteGrant,
        );
        match self.lifecycle.create_admitted(admitted, launch).await {
            Ok(
                ConversationCreateOutcome::Created { target, .. }
                | ConversationCreateOutcome::CreatedWithoutSettings { target, .. },
            ) => Ok(target),
            Ok(ConversationCreateOutcome::Pending { .. }) | Err(_) => {
                Err(remote_create_execution_failed(
                    "Codex start did not settle. Check the operation on the target Mac.",
                ))
            }
        }
    }
}

struct NativeLaunch {
    actor_policy: codex_acp_adapter::CreateActorPolicy,
    params: serde_json::Value,
    tools: CodexThreadTools,
    accounts: CodexCreateAccounts,
    codex_servers: Arc<dyn CodexBackendDirectory>,
    /// Where the server of this launch has its configuration, once it is found.
    codex_home: Option<PathBuf>,
    /// The account the launch was given, once it was.
    managed: Option<ManagedCreate>,
    launched: Option<SessionRef>,
    /// The server is not stopped for a sign-in before the session is stored.
    in_use: Option<NativeGenerationGate>,
    operation: OperationId,
    endpoint: EndpointRef,
    holder: Arc<UnmaterializedThreadHolder>,
    recorder: Arc<dyn codex_acp_adapter::ConversationOperationRecorder>,
    scopes: Arc<dyn codex_acp_adapter::ScratchScopeRegister>,
    native: Option<ManagedCodexLaunch>,
}

struct ManagedCreate {
    account: RecordedAccountProfileId,
    /// A new session was given its account by the pool. A fork stays on its source's, and
    /// takes its place there when it is first used.
    ticket: Option<(Arc<ManagedCodexServers>, CodexCreateTicket)>,
}

fn unavailable() -> Box<AdapterOperationFailure> {
    not_started("Codex backend or Router stdio bridge unavailable")
}

fn not_started(reason: impl std::fmt::Display) -> Box<AdapterOperationFailure> {
    failed_at("initialize", reason)
}

fn failed_at(stage: &str, reason: impl std::fmt::Display) -> Box<AdapterOperationFailure> {
    Box::new(AdapterOperationFailure {
        kind: collaboration_protocol::OperationFailureKind::Unavailable,
        service_kind: None,
        stage: stage.to_owned(),
        effect: collaboration_protocol::OperationEffect::None,
        message: reason.to_string(),
        code: None,
        data: None,
    })
}

impl NativeLaunch {
    /// The server this session is created on, once it runs. It is this launch's until the
    /// launch is over, so a sign-in does not stop it before the session is stored.
    async fn server(&mut self) -> Result<NativeGenerationGate, Box<AdapterOperationFailure>> {
        let gate = self.find_server().await?;
        self.in_use = Some(gate.clone());
        Ok(gate)
    }

    async fn find_server(&mut self) -> Result<NativeGenerationGate, Box<AdapterOperationFailure>> {
        let source = self.params.pointer("/_meta/codexRouter/forkThreadId");
        if let Some(source) = source.and_then(serde_json::Value::as_str) {
            // Only the server that has a thread can fork it.
            let source = SessionRef {
                endpoint: self.endpoint.clone(),
                session_id: source.to_owned().try_into().map_err(not_started)?,
            };
            let server = self
                .codex_servers
                .for_session(&source, CodexBackendUse::Dispatch)
                .await
                .map_err(not_started)?;
            if let Some(account) = server.account {
                let account = account.try_into().map_err(not_started)?;
                self.managed = Some(ManagedCreate {
                    account,
                    ticket: None,
                });
            }
            return Ok(self.found(server));
        }
        let servers = match &self.accounts {
            CodexCreateAccounts::Off => {
                let shared = self.codex_servers.shared().clone();
                return Ok(self.found(shared));
            }
            CodexCreateAccounts::WithoutOwner => {
                return Err(not_started(
                    "this Mac has no owner in Switchboard, so no Codex account can be used. Enroll it first",
                ));
            }
            CodexCreateAccounts::On(servers) => servers,
        };
        let create = servers.begin_create(None).await.map_err(not_started)?;
        let account = create.profile().as_uuid().try_into().map_err(not_started)?;
        let (worker, ticket) = create.on_worker().await.map_err(not_started)?;
        self.managed = Some(ManagedCreate {
            account,
            ticket: Some((servers.clone(), ticket)),
        });
        Ok(self.found(worker.backend))
    }

    fn found(&mut self, server: NativeControlBackend) -> NativeGenerationGate {
        self.codex_home = Some(server.codex_home);
        server.gate
    }
}

impl ManagedCodexLaunchPort for NativeLaunch {
    type Binding = PendingCodexBinding;
    fn scratch_folder(&self) -> Option<collaboration_protocol::ProviderWorkingDirectory> {
        self.params
            .pointer("/_meta/codexRouter/scratchPath")?
            .as_str()?
            .to_owned()
            .try_into()
            .ok()
    }

    fn panic_cleanup_handle(&self) -> Option<PanicCleanupHandle> {
        let recorder = Arc::clone(&self.recorder);
        Some(Arc::new(move |operation| {
            let recorder = Arc::clone(&recorder);
            Box::pin(async move {
                let _ = recorder.record_failure(&operation, false).await;
            })
        }))
    }

    async fn launch(
        &mut self,
        token_file: PathBuf,
    ) -> Result<(SessionRef, Self::Binding), Box<AdapterOperationFailure>> {
        if self.tools.bridge.is_none() || self.scratch_folder().is_none() {
            return Err(unavailable());
        }
        let gate = self.server().await?;
        let admission = gate.acquire().map_err(|_| unavailable())?;
        if let Some(home) = &self.codex_home {
            self.tools.codex_home.clone_from(home);
        }
        let schemas = admission
            .schemas()
            .filter(|schemas| schemas.supports_server_messages())
            .ok_or_else(unavailable)?;
        collaboration_client::prepare_codex_session_new(&self.params)
            .await
            .map_err(|error| Box::new(error.into_parts().0))?;
        let RouterThreadServers {
            servers, settings, ..
        } = self
            .tools
            .servers_with(&token_file)
            .await
            .ok_or_else(unavailable)?;
        *self.params.get_mut("mcpServers").ok_or_else(unavailable)? =
            serde_json::Value::Array(servers);
        let native = self.native.insert(ManagedCodexLaunch {
            actor_policy: self.actor_policy,
            backend_path: admission.backend_path().to_owned(),
            generation: admission.generation().clone(),
            retirement: admission.retirement(),
            schemas,
            holder: self.holder.clone(),
            recorder: self.recorder.clone(),
            scratch_scopes: self.scopes.clone(),
            operation: self.operation.clone(),
            endpoint: self.endpoint.clone(),
            server_settings: settings,
        });
        let (target, binding) = native.launch(self.params.take()).await?;
        self.launched = Some(target.clone());
        Ok((target, binding))
    }

    fn account(&self) -> Option<RecordedAccountProfileId> {
        self.managed.as_ref().map(|managed| managed.account)
    }

    // The reservation of the account goes with `self`.
    async fn discard(self) {
        if let Some(native) = self.native {
            native.discard().await;
        }
    }

    async fn activate(
        self,
        binding: Self::Binding,
    ) -> Result<ConversationCreateOutcome, Box<AdapterOperationFailure>> {
        let native = self.native.ok_or_else(unavailable)?;
        if let Some((servers, ticket)) = self.managed.and_then(|managed| managed.ticket) {
            let target = self.launched.ok_or_else(unavailable)?;
            if let Err(error) = servers.settle_create(ticket, &target).await {
                native.discard().await;
                return Err(failed_at("settlement", error));
            }
        }
        native.activate(binding).await
    }
}

#[cfg(test)]
#[path = "managed_codex_composition_test.rs"]
mod tests;
