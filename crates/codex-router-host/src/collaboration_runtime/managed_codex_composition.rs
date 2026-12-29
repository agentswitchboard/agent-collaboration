//! Connect the registration owner to native ACP launch and the Host's token registry.
use crate::codex_thread_loading::CodexThreadTools;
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
use collaboration_runtime::{NativeGenerationGate, UnmaterializedThreadHolder};
use collaboration_service::{PendingCreateTokenCustody, SessionMcpTokenRegistry};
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
) -> impl Fn(&SessionRef) + Send + Sync + 'static {
    let release = codex_release(holder);
    let tokens = Arc::downgrade(tokens);
    move |target| {
        if let Some(tokens) = tokens.upgrade() {
            tokens.revoke_session(target);
        }
        release(target);
    }
}

pub(super) struct CodexCreateAdapter {
    pub service_directory: PathBuf,
    pub endpoint: EndpointRef,
    pub lifecycle: Arc<ManagedCodexSessionLifecycle<CodexBearers>>,
    pub holder: Arc<UnmaterializedThreadHolder>,
    pub gate: NativeGenerationGate,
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
            gate: self.gate.clone(),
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
    gate: NativeGenerationGate,
    operation: OperationId,
    endpoint: EndpointRef,
    holder: Arc<UnmaterializedThreadHolder>,
    recorder: Arc<dyn codex_acp_adapter::ConversationOperationRecorder>,
    scopes: Arc<dyn codex_acp_adapter::ScratchScopeRegister>,
    native: Option<ManagedCodexLaunch>,
}

fn unavailable() -> Box<AdapterOperationFailure> {
    Box::new(AdapterOperationFailure {
        kind: collaboration_protocol::OperationFailureKind::Unavailable,
        service_kind: None,
        stage: "initialize".to_owned(),
        effect: collaboration_protocol::OperationEffect::None,
        message: "Codex backend or Router stdio bridge unavailable".to_owned(),
        code: None,
        data: None,
    })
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
        let admission = self.gate.acquire().map_err(|_| unavailable())?;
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
        native.launch(self.params.take()).await
    }

    async fn discard(self) {
        if let Some(native) = self.native {
            native.discard().await;
        }
    }

    async fn activate(
        self,
        binding: Self::Binding,
    ) -> Result<ConversationCreateOutcome, Box<AdapterOperationFailure>> {
        self.native.ok_or_else(unavailable)?.activate(binding).await
    }
}
