//! Connect the registration owner to native ACP launch and the Host's token registry.
use crate::{
    codex_managed_workers::{CodexCreateTicket, ManagedCodexServers},
    codex_thread_loading::RouterToolsOfThread,
};
use acp_client_runtime::{McpHttpServer, McpStdioBridge};
use codex_acp_adapter::{
    CodexSessionAccess, ManagedCodexLaunch, PendingCodexBinding, UnmaterializedBindingStore,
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
    CodexBackendDirectory, CodexBackendUse, NativeGenerationGate, UnmaterializedThreadHolder,
};
use collaboration_service::{PendingCreateTokenCustody, SessionMcpTokenRegistry};
use futures_util::future::BoxFuture;
use interactive_session_token_file::ManagedSessionTokenFiles;
use std::{
    io,
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use switchboard_harness_baseline::{
    RouterEndpoints, RouterTools, plain_codex_servers_off, run_without_asking,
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

    fn ensure_bound_if_missing(&self, target: &SessionRef) -> io::Result<()> {
        self.0.ensure_managed_token_file(target)
    }

    fn revoke_session(&self, target: &SessionRef) {
        self.0.revoke_session(target);
    }
}

pub(super) struct CodexAccess {
    pub endpoint: EndpointRef,
    pub lifecycle: Arc<ManagedCodexSessionLifecycle<CodexBearers>>,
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
            let target = SessionRef {
                endpoint: self.endpoint.clone(),
                session_id: session_id.to_owned().try_into().map_err(io::Error::other)?,
            };
            self.lifecycle
                .require_open_session(&target)
                .await
                .map_err(io::Error::other)?;
            self.lifecycle
                .ensure_bearer_if_registered(&target)
                .await
                .map_err(|failure| io::Error::other(failure.message()))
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

/// The connectors are other people's tools, so they stay asked for.
fn is_routers_own(server: &str) -> bool {
    RouterTools::ALL
        .into_iter()
        .any(|tools| tools.session_server() == server)
}

/// What a new thread on an account's server needs besides its servers: the Router's own run
/// without a question, and the plain set of the account's configuration is off.
fn thread_server_settings(
    servers: &[McpHttpServer],
    router: &RouterEndpoints,
) -> serde_json::Map<String, serde_json::Value> {
    let mut settings = plain_codex_servers_off(router);
    for server in servers.iter().filter(|server| is_routers_own(&server.name)) {
        let mut entry = serde_json::Map::new();
        run_without_asking(&mut entry);
        settings.insert(server.name.clone(), serde_json::Value::Object(entry));
    }
    settings
}

/// The tools of a session that this Router created, with the session's own credential file.
pub(super) struct RouterToolsOfCodex {
    pub lifecycle: Arc<ManagedCodexSessionLifecycle<CodexBearers>>,
    pub credentials: ManagedSessionTokenFiles,
    pub servers: Vec<McpHttpServer>,
    pub router: RouterEndpoints,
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
                .map_err(|failure| io::Error::other(failure.message()))?;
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
                    if is_routers_own(&name) {
                        run_without_asking(&mut entry);
                    }
                    servers.insert(name, serde_json::Value::Object(entry));
                }
            }
            servers.extend(plain_codex_servers_off(&self.router));
            Ok(servers)
        })
    }
}

pub(super) struct CodexCreateAdapter {
    pub accounts: CodexCreateAccounts,
    pub lifecycle: Arc<ManagedCodexSessionLifecycle<CodexBearers>>,
    pub holder: Arc<UnmaterializedThreadHolder>,
    pub codex_servers: Arc<dyn collaboration_runtime::CodexBackendDirectory>,
    pub recorder: Arc<dyn codex_acp_adapter::ConversationOperationRecorder>,
    pub scopes: Arc<dyn codex_acp_adapter::ScratchScopeRegister>,
    pub servers: Vec<McpHttpServer>,
    pub router: RouterEndpoints,
    pub bridge: Option<McpStdioBridge>,
    pub clock: Arc<dyn router_clock::RuntimeClock>,
}

impl CodexConversationCreatePort for CodexCreateAdapter {
    fn create(&self, create: CodexConversationCreate) -> CodexConversationCreateFuture<'_> {
        Box::pin(async move {
            let authority = create
                .authority
                .map(|(caller, workspace)| (caller.session().clone(), workspace));
            let launch = NativeLaunch {
                params: create.session_new,
                servers: self.servers.clone(),
                router: self.router.clone(),
                bridge: self.bridge.clone(),
                accounts: self.accounts.clone(),
                codex_servers: self.codex_servers.clone(),
                managed: None,
                launched: None,
                in_use: None,
                recorder: self.recorder.clone(),
                scopes: self.scopes.clone(),
                operation: create.request.operation_id.clone(),
                endpoint: create.request.endpoint.clone(),
                holder: self.holder.clone(),
                native: None,
            };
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

struct NativeLaunch {
    params: serde_json::Value,
    servers: Vec<McpHttpServer>,
    router: RouterEndpoints,
    bridge: Option<McpStdioBridge>,
    accounts: CodexCreateAccounts,
    codex_servers: Arc<dyn CodexBackendDirectory>,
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
            return Ok(server.gate);
        }
        let servers = match &self.accounts {
            CodexCreateAccounts::Off => return Ok(self.codex_servers.shared().gate.clone()),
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
        Ok(worker.backend.gate)
    }
}

impl ManagedCodexLaunchPort for NativeLaunch {
    type Binding = PendingCodexBinding;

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
        let bridge = self.bridge.as_ref().ok_or_else(unavailable)?;
        let bridge = bridge.clone();
        let gate = self.server().await?;
        let admission = gate.acquire().map_err(|_| unavailable())?;
        let schemas = admission
            .schemas()
            .filter(|schemas| schemas.supports_server_messages())
            .ok_or_else(unavailable)?;
        collaboration_client::prepare_codex_session_new(&self.params)
            .await
            .map_err(|error| Box::new(error.into_parts().0))?;
        *self.params.get_mut("mcpServers").ok_or_else(unavailable)? = serde_json::Value::Array(
            self.servers
                .iter()
                .map(|server| server.codex_stdio(&bridge, &token_file))
                .collect(),
        );
        let native = self.native.insert(ManagedCodexLaunch {
            backend_path: admission.backend_path().to_owned(),
            generation: admission.generation().clone(),
            retirement: admission.retirement(),
            schemas,
            holder: self.holder.clone(),
            recorder: self.recorder.clone(),
            scratch_scopes: self.scopes.clone(),
            operation: self.operation.clone(),
            endpoint: self.endpoint.clone(),
            server_settings: if self.managed.is_some() {
                thread_server_settings(&self.servers, &self.router)
            } else {
                serde_json::Map::new()
            },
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
