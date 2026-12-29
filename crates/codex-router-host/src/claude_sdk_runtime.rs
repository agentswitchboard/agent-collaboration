//! Compose the installed SDK bridge with one endpoint's controller and approval custody.
use crate::{
    ConnectionShutdown, ExternalProviderAdmission, ExternalProviderApprovalContext,
    ExternalProviderBinding, ExternalProviderLaunch, ExternalProviderRuntime,
    ExternalProviderRuntimeError, HarnessConnection, PromptRefusal, PromptSelectionRefusal,
    external_provider_supervisor::harness_connection::{HostApprovalAttachment, HostConnection},
    session_owner_ingress::SessionOwnerIngress,
    session_owner_lifecycle_reports::SessionHarnessProvider,
};
use acp_client_runtime::{LaunchEnvPolicy, McpHttpServer};
use claude_sdk_harness::{
    ClaudeSdkProvider, inspect_claude_sdk_installation,
    provider_binding::ProviderConfig,
    session_controls::{Controls, PromptPreparationError, SideQuestion, prepare_prompt},
    settings_catalog::capabilities,
};
use collaboration_protocol::{OperationId, ProviderBindingIdentity, ProviderTransport};
use provider_session_machines::{
    ProviderSettingKind, SessionGeneration,
    harness_lifecycle::{OpenAttempt, TransportRun},
    session_owner::{OwnerIncarnation, RequestFuture},
};
use router_clock::RuntimeClock;
use serde_json::json;
use session_event_model::{
    CapabilityReport, ExternalProviderApprovalRefusalReason, PreparedPrompt, ProviderTurnInput,
};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};
use switchboard_harness_controller::external_provider_supervisor::harness_connection::{
    ApprovedAccess, ForkCustodyHook, ForkOpening, ForkReply,
};
use switchboard_session_payloads::side_question::SideQuestionReply;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

type Grants = Arc<Mutex<BTreeSet<ApprovedAccess>>>;
struct AccessLease(Grants, ApprovedAccess);
impl Drop for AccessLease {
    fn drop(&mut self) {
        if let Ok(mut grants) = self.0.lock() {
            grants.remove(&self.1);
        }
    }
}
fn consume(grants: &Grants, key: ApprovedAccess) -> bool {
    grants.lock().is_ok_and(|mut g| g.remove(&key))
}

pub(crate) struct ClaudeSdkRuntime {
    controls: Controls,
    admission: ExternalProviderAdmission,
    servers: Vec<McpHttpServer>,
    denied: Vec<String>,
    retirement: CancellationToken,
    approvals: Arc<OnceLock<HostApprovalAttachment>>,
    grants: Grants,
    provider: OnceLock<Arc<ClaudeSdkProvider<ExternalProviderApprovalContext>>>,
}
impl ClaudeSdkRuntime {
    pub(crate) fn selected(launch: &ExternalProviderLaunch) -> bool {
        launch.arguments.is_empty()
            && (launch
                .executable
                .file_name()
                .is_some_and(|name| name == "node" || name == "node.exe")
                || launch
                    .environment
                    .iter()
                    .any(|(name, _)| name == "SWITCHBOARD_CLAUDE_SDK_PATH"))
    }
    pub(crate) async fn start(
        launch: ExternalProviderLaunch,
        servers: Vec<McpHttpServer>,
        denied: Vec<String>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Result<Self, ExternalProviderRuntimeError> {
        let configured = |key: &str| {
            launch
                .environment
                .iter()
                .rev()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value)
        };
        let explicit = configured("SWITCHBOARD_CLAUDE_SDK_PATH").map(PathBuf::from);
        let path = configured("PATH")
            .map(std::ffi::OsString::from)
            .or_else(|| std::env::var_os("PATH"));
        let node = crate::provider_executable::resolve_account_executable(
            &launch.executable,
            path.as_deref(),
            None,
        )
        .ok_or_else(|| {
            ExternalProviderRuntimeError::Launch("Node 22 or newer is required".into())
        })?;
        let mut installed = inspect_claude_sdk_installation(node, explicit, clock.clone())
            .await
            .map_err(|e| ExternalProviderRuntimeError::Launch(e.to_string()))?;
        if let Some(warning) = installed.warning {
            tracing::warn!("{warning}");
        }
        installed.launch.clear_environment =
            launch.env_policy == LaunchEnvPolicy::ClearAndAllowlist;
        installed.launch.environment = launch.environment.into_iter().collect();
        let admission = ExternalProviderAdmission {
            runtime_name: Some("Claude Agent SDK".into()),
            runtime_version: Some(installed.version.to_string()),
            supports_load: true,
            supports_mcp_http: true,
            supports_steering: true,
        };
        Ok(Self {
            admission,
            controls: Controls {
                launch: installed.launch,
                clock,
            },
            servers,
            denied,
            retirement: CancellationToken::new(),
            approvals: Arc::default(),
            grants: Arc::default(),
            provider: OnceLock::new(),
        })
    }
    pub(crate) fn into_binding(self, identity: ProviderBindingIdentity) -> ExternalProviderBinding {
        let retirement = self.retirement.clone();
        ExternalProviderBinding::new(
            identity,
            Arc::new(self),
            retirement,
            Arc::new(SessionOwnerIngress::default()),
            #[cfg(any(test, feature = "test-support"))]
            Default::default(),
            #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
            acp_client_runtime::work_call_observation::host_work_observation_sink(),
        )
    }
    fn build_provider(
        &self,
        tasks: TaskTracker,
    ) -> Arc<ClaudeSdkProvider<ExternalProviderApprovalContext>> {
        let attachments = self.approvals.clone();
        let lookup = attachments.clone();
        let creates = self.grants.clone();
        let elevations = self.grants.clone();
        let servers = self.servers.clone();
        let denied = self.denied.clone();
        let config = ProviderConfig {
            launch: self.controls.launch.clone(),
            clock: self.controls.clock.clone(),
            retirement: self.retirement.clone(),
            tasks,
            approvals: Arc::new(move || attachments.get()?.claude_sdk.clone()),
            authorize_full_access: Arc::new(move |attempt| match attempt {
                OpenAttempt::Create(create) => consume(&creates, ApprovedAccess::Create(create.0)),
                OpenAttempt::Restore(_) => false,
            }),
            authorize_elevation: Arc::new(move |key| {
                consume(&elevations, ApprovedAccess::Elevate(key.input_id.clone()))
            }),
            setup: Arc::new(move |setup| {
                let mut mcp = serde_json::Map::new();
                for server in &servers {
                    let Some(auth) = &setup.mcp_session_auth else {
                        return serde_json::Value::Null;
                    };
                    let headers = json!({"Authorization":format!("Bearer {}",auth.bearer_token())});
                    mcp.insert(
                        server.name.clone(),
                        json!({"type":"http","url":server.url,"headers":headers}),
                    );
                }
                json!({"mcpServers":mcp,"deniedMcpServers":denied})
            }),
        };
        Arc::new(ClaudeSdkProvider::new(
            config,
            Arc::new(move |ctx: &ExternalProviderApprovalContext| {
                lookup
                    .get()?
                    .acp
                    .local_session_binding(&ctx.provider_session_id())
            }),
        ))
    }
}
impl HostConnection for ClaudeSdkRuntime {
    fn attach_approval_custody(&self, mut attachment: HostApprovalAttachment) {
        if let Some(sdk) = &mut attachment.claude_sdk {
            sdk.router_tools = self
                .servers
                .iter()
                .flat_map(|s| {
                    s.tool_names
                        .iter()
                        .map(|tool| (s.name.clone(), tool.clone()))
                })
                .collect();
        }
        let _ = self.approvals.set(attachment);
    }
}
impl HarnessConnection for ClaudeSdkRuntime {
    fn approved_access(&self, key: ApprovedAccess) -> Option<Box<dyn Send + Sync>> {
        if !self.grants.lock().ok()?.insert(key.clone()) {
            return None;
        }
        Some(Box::new(AccessLease(self.grants.clone(), key)))
    }
    fn session_provider(&self, tasks: TaskTracker) -> Arc<SessionHarnessProvider> {
        self.provider
            .get_or_init(|| self.build_provider(tasks))
            .clone()
    }
    fn capabilities(
        &self,
        observed: Option<CapabilityReport>,
    ) -> RequestFuture<'_, CapabilityReport> {
        Box::pin(async move { observed.unwrap_or_else(capabilities) })
    }
    fn prepare_prompt(
        &self,
        input: ProviderTurnInput,
        _: Option<CapabilityReport>,
    ) -> RequestFuture<'_, Result<PreparedPrompt, PromptRefusal>> {
        Box::pin(async move {
            prepare_prompt(input).map_err(|error| PromptRefusal::Selection {
                kind: match &error {
                    PromptPreparationError::InvalidSelection => {
                        PromptSelectionRefusal::InvalidSelection
                    }
                    PromptPreparationError::UnsupportedMediaType(_) => {
                        PromptSelectionRefusal::Unsupported
                    }
                },
                message: error.to_string(),
            })
        })
    }
    fn take_permission_refusal(
        &self,
        _: &OperationId,
    ) -> Option<ExternalProviderApprovalRefusalReason> {
        None
    }
    fn reuses_setting_confirmation(&self, _: ProviderSettingKind) -> bool {
        false
    }
    fn ended_on_oversized_message(&self) -> bool {
        false
    }
    fn notify_session_closed_for_run(
        &self,
        id: &str,
        incarnation: OwnerIncarnation,
        generation: SessionGeneration,
    ) {
        if let Some(provider) = self.provider.get() {
            provider.notify_session_closed(
                id,
                Some(TransportRun {
                    incarnation,
                    generation,
                }),
            )
        }
    }
    fn notify_session_closed(&self, id: &str) {
        if let Some(provider) = self.provider.get() {
            provider.notify_session_closed(id, None)
        }
    }
    fn shutdown(&self) -> RequestFuture<'_, ConnectionShutdown> {
        self.retirement.cancel();
        Box::pin(async { ConnectionShutdown::Stopped })
    }
    fn run_ephemeral_side_question(
        &self,
        opening: ForkOpening,
        question: String,
        timeout: std::time::Duration,
        cancel: CancellationToken,
        on_forked: ForkCustodyHook,
        on_deleted: ForkCustodyHook,
    ) -> RequestFuture<'_, SideQuestionReply> {
        Box::pin(self.controls.ask(SideQuestion {
            opening,
            question,
            timeout,
            cancel,
            on_forked,
            on_deleted,
        }))
    }
    fn fork_session(&self, opening: ForkOpening) -> RequestFuture<'_, ForkReply> {
        Box::pin(self.controls.fork(opening))
    }
    fn discard_fork(&self, id: String) -> RequestFuture<'_, ()> {
        Box::pin(async move {
            let _ = self.controls.delete(id).await;
        })
    }
    fn delete_ephemeral_fork(&self, id: String) -> RequestFuture<'_, bool> {
        Box::pin(self.controls.delete(id))
    }
}

/// The common publication inputs for an initialized worker.
pub(crate) enum StartedProvider {
    Acp(Box<ExternalProviderRuntime>),
    Sdk(Box<ClaudeSdkRuntime>),
}
impl StartedProvider {
    pub(crate) fn acp(runtime: ExternalProviderRuntime) -> Self {
        Self::Acp(Box::new(runtime))
    }
    pub(crate) fn sdk(runtime: ClaudeSdkRuntime) -> Self {
        Self::Sdk(Box::new(runtime))
    }
    pub(crate) fn transport(&self) -> ProviderTransport {
        match self {
            Self::Acp(_) => ProviderTransport::StdioAcp,
            Self::Sdk(_) => ProviderTransport::LocalProtocol,
        }
    }
    pub(crate) fn admission(&self) -> &ExternalProviderAdmission {
        match self {
            Self::Acp(r) => r.admission(),
            Self::Sdk(r) => &r.admission,
        }
    }
    pub(crate) fn retirement(&self) -> CancellationToken {
        match self {
            Self::Acp(r) => r.retirement(),
            Self::Sdk(r) => r.retirement.clone(),
        }
    }
    pub(crate) async fn set_endpoint_id(&self, id: String) {
        if let Self::Acp(r) = self {
            r.set_endpoint_id(id).await
        }
    }
    pub(crate) fn into_binding(self, identity: ProviderBindingIdentity) -> ExternalProviderBinding {
        match self {
            Self::Acp(r) => r.into_binding(identity),
            Self::Sdk(r) => r.into_binding(identity),
        }
    }
}
