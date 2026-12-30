//! Join existing child lifecycle facts to the independent public collaboration runtime.
use crate::{
    AppServerChild, BackendSchemaEvidence, CollaborationRuntime, CollaborationRuntimeInputs,
    HostConfig, HostInstance, RemoteControlServerName,
};
use router_clock::RuntimeClock as _;
use std::{io, path::PathBuf, sync::Arc};
use tokio_util::sync::CancellationToken;

pub(super) struct CollaborationLifecycle {
    agent_skills: Option<switchboard_agent_skill::AgentSkills>,
    owner_human_id: Option<message_board::HumanId>,
    directory: PathBuf,
    message_roots: Option<crate::collaboration_runtime::HostMessageStartup>,
    codex_home: PathBuf,
    peer_registry_directory: Option<PathBuf>,
    antigravity_conversations_directory: Option<PathBuf>,
    backend_socket: PathBuf,
    mcp_bind: std::net::SocketAddr,
    mcp_stdio_bridge: Option<crate::McpStdioBridge>,
    remote_access: Option<crate::RemoteAccess>,
    router_proxy_endpoint: std::net::SocketAddr,
    external_provider_startups: Vec<crate::ExternalProviderStartup>,
    harness_accounts_v2: bool,
    provider_operation_retention_days: Option<std::num::NonZeroU32>,
    own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy,
    remote_control_server_name: Option<RemoteControlServerName>,
    router_executable_check: std::sync::Arc<dyn collaboration_mcp::RouterExecutableCheck>,
    clock: Arc<router_clock::SystemRuntimeClock>,
    runtime: Option<CollaborationRuntime>,
    stop_requested: CancellationToken,
    stop_now: CancellationToken,
    published_child: Option<u32>,
    schema_digest: Option<[u8; 32]>,
}
impl CollaborationLifecycle {
    #[expect(
        clippy::too_many_arguments,
        reason = "Runtime creation and retirement share the foreground Host's stop signals."
    )]
    pub(super) async fn start(
        config: &HostConfig,
        instance: &HostInstance,
        child: &AppServerChild,
        remote_control_server_name: Option<RemoteControlServerName>,
        router_executable_check: std::sync::Arc<dyn collaboration_mcp::RouterExecutableCheck>,
        clock: Arc<router_clock::SystemRuntimeClock>,
        session_read_facts: crate::collaboration_runtime::session_read_composition::SessionReadHostFacts,
        stop_signals: &super::stop_signals::HostStopSignals,
    ) -> io::Result<Option<Self>> {
        let Some(directory) = config.collaboration_directory() else {
            return Ok(None);
        };
        let preparation_started_at = clock.monotonic_now();
        let router_secret_root = config.coordination_paths().router_secret_root();
        let external_provider_startups =
            crate::claude_provider_launch_environment::provider_launches_for_accounts_mode(
                config.provider_launches(),
                config.harness_accounts_v2(),
                config.router_endpoint(),
                router_secret_root.as_deref(),
            )
            .await?;
        crate::debug_readiness_timing::record_with_clock(
            "providerEnvironmentConfigured",
            preparation_started_at,
            clock.as_ref(),
        );
        let mut owner = Self {
            agent_skills: config.agent_skills().cloned(),
            owner_human_id: config.owner_human_id().cloned(),
            directory: directory.to_owned(),
            message_roots: config
                .coordination_paths()
                .router_root()
                .zip(router_secret_root)
                .map(|(root, secrets)| {
                    let startup = crate::collaboration_runtime::HostMessageStartup::new(
                        root.to_owned(),
                        secrets,
                    )
                    .with_session_read_facts(session_read_facts);
                    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
                    let startup = startup.with_fixture(config.message_system_fixture());
                    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
                    let startup = with_configured_session_custody(startup, config);
                    startup
                }),
            codex_home: config
                .collaboration_codex_home()
                .ok_or_else(|| io::Error::other("collaboration requires explicit Codex home"))?
                .to_owned(),
            peer_registry_directory: config
                .collaboration_peer_registry_directory()
                .map(PathBuf::from),
            antigravity_conversations_directory: config
                .collaboration_antigravity_conversations_directory()
                .map(PathBuf::from),
            backend_socket: config.app_server_socket().to_owned(),
            mcp_bind: config.mcp_bind(),
            mcp_stdio_bridge: config.mcp_stdio_bridge.clone(),
            remote_access: config.remote_access(),
            router_proxy_endpoint: config.router_endpoint(),
            external_provider_startups,
            harness_accounts_v2: config.harness_accounts_v2(),
            provider_operation_retention_days: config.provider_operation_retention_days(),
            own_program_policy: config.own_program_policy().clone(),
            remote_control_server_name,
            router_executable_check,
            clock,
            runtime: None,
            stop_requested: stop_signals.stop_requested.clone(),
            stop_now: stop_signals.stop_now.clone(),
            published_child: None,
            schema_digest: None,
        };
        if let Err(error) = owner.synchronize(instance, Some(child), || {}).await {
            let cleanup = owner.shutdown().await;
            return Err(match cleanup {
                Ok(()) => error,
                Err(cleanup) => io::Error::other(format!("{error}; startup cleanup: {cleanup}")),
            });
        }
        crate::debug_readiness_timing::record_with_clock(
            "collaborationSynchronized",
            preparation_started_at,
            owner.clock.as_ref(),
        );
        Ok(Some(owner))
    }
    pub(super) async fn synchronize(
        &mut self,
        instance: &HostInstance,
        child: Option<&AppServerChild>,
        before_runtime_retirement: impl FnOnce(),
    ) -> io::Result<()> {
        let Some(child) = child else {
            if self.published_child.take().is_some()
                && let Some(runtime) = &mut self.runtime
            {
                runtime.backend_unavailable(
                    timestamp()?,
                    "Native backend transitioning"
                        .to_owned()
                        .try_into()
                        .map_err(io::Error::other)?,
                )?;
            }
            return Ok(());
        };
        if self.published_child == Some(child.process.process_id()) {
            return Ok(());
        }
        let export = child.schema_export();
        let digest = export.as_ref().map(|export| *export.bundle().digest());
        if self.runtime.is_some() && digest != self.schema_digest {
            // The manifest's native schema digest and the tool schemas bound to it are fixed for
            // a runtime; a changed native schema starts a new one.
            before_runtime_retirement();
            self.shutdown().await?;
            // A stop during retirement must not start another set of agent programs.
            if self.stop_requested.is_cancelled() {
                return Ok(());
            }
        }
        if self.runtime.is_none() {
            let inputs_started_at = self.clock.monotonic_now();
            use std::os::unix::fs::DirBuilderExt;
            match std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&self.directory)
            {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            instance
                .clear_stale_endpoint_sockets(&self.directory)
                .await?;
            crate::debug_readiness_timing::record_with_clock(
                "collaborationInputsReady",
                inputs_started_at,
                self.clock.as_ref(),
            );
            let mut runtime = CollaborationRuntime::start_for_host_with_router_proxy_endpoint(
                crate::HostCollaborationInputs {
                    message_roots: self.message_roots.clone(),
                    antigravity_conversations_directory: self
                        .antigravity_conversations_directory
                        .clone(),
                    collaboration_runtime: CollaborationRuntimeInputs {
                        directory: self.directory.clone(),
                        codex_home: self.codex_home.clone(),
                        backend_socket: self.backend_socket.clone(),
                        mcp_bind: self.mcp_bind,
                        mcp_stdio_bridge: self.mcp_stdio_bridge.clone(),
                        native_schema: export.clone(),
                        peer_registry_directory: self.peer_registry_directory.clone(),
                        remote_control_server_name: self.remote_control_server_name.clone(),
                        owner_human_id: self.owner_human_id.clone(),
                    },
                    router_proxy_endpoint: self.router_proxy_endpoint,
                    remote_access: self.remote_access,
                    harness_accounts_v2: self.harness_accounts_v2,
                    provider_operation_retention_days: self.provider_operation_retention_days,
                    own_program_policy: self.own_program_policy.clone(),
                },
                self.external_provider_startups.clone(),
                std::sync::Arc::clone(&self.router_executable_check),
                self.clock.clone(),
                &self.stop_now,
                #[cfg(test)]
                None,
            )
            .await?;
            if let Err(error) = runtime.start_scratch_sweep(
                std::sync::Arc::new(crate::SystemScratchSweepClock),
                std::sync::Arc::new(crate::LoggedScratchSweepEvents),
            ) {
                tracing::warn!(%error, "scratch sweep not started; folders are kept");
            }
            if let Some(skills) = self.agent_skills.take() {
                drop(crate::collaboration_runtime::agent_skill_startup::start(
                    skills,
                ));
            }
            self.runtime = Some(runtime);
            self.schema_digest = digest;
        }
        let runtime = self
            .runtime
            .as_mut()
            .ok_or_else(|| io::Error::other("collaboration runtime missing"))?;
        runtime
            .backend_ready(
                timestamp()?,
                export.as_ref().map(|export| BackendSchemaEvidence {
                    running_executable: child.identity(),
                    export,
                }),
            )
            .await?;
        self.published_child = Some(child.process.process_id());
        Ok(())
    }
    pub(super) async fn listener_failure(&mut self) -> crate::CollaborationFailure {
        match &mut self.runtime {
            Some(runtime) => runtime.listener_failure().await,
            None => std::future::pending().await,
        }
    }
    pub(super) fn mcp_listen_address(&self) -> Option<std::net::SocketAddr> {
        self.runtime
            .as_ref()
            .map(CollaborationRuntime::mcp_listen_address)
    }

    pub(super) fn interactive_session_admission(
        &self,
    ) -> Option<Arc<switchboard_session_registration::InteractiveSessionAdmissionService>> {
        self.runtime
            .as_ref()
            .and_then(CollaborationRuntime::interactive_session_admission)
    }

    pub(super) fn account_status_source(
        &self,
    ) -> Option<crate::harness_accounts_composition::AccountStatusSource> {
        self.runtime.as_ref()?.account_status_source()
    }

    pub(super) fn rex_binding(&self) -> Option<crate::rex_composition::RexHostBinding> {
        self.runtime
            .as_ref()
            .and_then(|runtime| runtime.rex_binding.clone())
    }

    pub(super) fn message_system_status(&self) -> Option<crate::MessageSystemObservation> {
        self.runtime
            .as_ref()
            .and_then(CollaborationRuntime::message_status)
    }

    pub(super) async fn shutdown(&mut self) -> io::Result<()> {
        self.published_child = None;
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_with_stop_now(&self.stop_now).await?;
        }
        Ok(())
    }
}
/// Hands a debug launcher's custody to the message services in place of the login Keychain's.
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
fn with_configured_session_custody(
    startup: crate::collaboration_runtime::HostMessageStartup,
    config: &HostConfig,
) -> crate::collaboration_runtime::HostMessageStartup {
    match config.session_key_custody_fixture() {
        Some(fixture) => startup.with_session_key_custody_fixture(fixture.custody()),
        None => startup,
    }
}

pub(super) async fn wait_failure(
    owner: &mut Option<CollaborationLifecycle>,
) -> crate::CollaborationFailure {
    match owner {
        Some(owner) => owner.listener_failure().await,
        None => std::future::pending().await,
    }
}
fn timestamp() -> io::Result<collaboration_protocol::ObservationTimestamp> {
    chrono::Utc::now()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        .try_into()
        .map_err(io::Error::other)
}
