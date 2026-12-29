//! Validated immutable host paths, endpoints, and deadline inputs.

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::path::Path;
use std::path::PathBuf;
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
use std::sync::Arc;
use std::time::Duration;

use thiserror::Error;

/// Router-root-owned coordination artifacts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostCoordinationPaths {
    operator_socket: PathBuf,
    instance_lock: PathBuf,
}

impl HostCoordinationPaths {
    /// Resolves the Host's coordination artifacts from its owning Router root.
    #[must_use]
    pub fn for_router_root(root: &Path) -> Self {
        Self::new(root.join("host.sock"), root.join("host.lock"))
    }

    /// Creates coordination paths previously resolved by the CLI.
    #[must_use]
    pub const fn new(operator_socket: PathBuf, instance_lock: PathBuf) -> Self {
        Self {
            operator_socket,
            instance_lock,
        }
    }

    /// Returns the private operator socket path.
    #[must_use]
    pub fn operator_socket(&self) -> &Path {
        &self.operator_socket
    }

    /// Returns the stable inert lock-artifact path.
    #[must_use]
    pub fn instance_lock(&self) -> &Path {
        &self.instance_lock
    }

    /// Returns the Router root that owns these coordination artifacts.
    #[must_use]
    pub fn router_root(&self) -> Option<&Path> {
        self.instance_lock.parent()
    }

    /// Returns the pooled credential directory under the same router root.
    #[must_use]
    pub fn router_secret_root(&self) -> Option<PathBuf> {
        self.router_root()
            .map(|router_root| router_root.join("secrets"))
    }
}

/// Returns the collaboration service directory owned by this Router root.
#[must_use]
pub fn router_collaboration_directory(root: &Path) -> PathBuf {
    root.join("agent-communication")
}

/// The session key custody a debug-only launcher injects; absent from every release build.
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[derive(Clone)]
pub struct HostSessionKeyCustodyFixture(
    Arc<codex_router_secret_store::data_key_custody::KeychainDataKeyCustody>,
);

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
impl HostSessionKeyCustodyFixture {
    #[must_use]
    pub fn new(
        custody: codex_router_secret_store::data_key_custody::KeychainDataKeyCustody,
    ) -> Self {
        Self(Arc::new(custody))
    }

    pub(crate) fn custody(
        &self,
    ) -> codex_router_secret_store::data_key_custody::KeychainDataKeyCustody {
        self.0.as_ref().clone()
    }
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
impl std::fmt::Debug for HostSessionKeyCustodyFixture {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HostSessionKeyCustodyFixture")
            .finish_non_exhaustive()
    }
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
impl PartialEq for HostSessionKeyCustodyFixture {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
impl Eq for HostSessionKeyCustodyFixture {}

/// Validated host inputs with router-owned and Codex-owned paths kept separate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostConfig {
    agent_skills: Option<switchboard_agent_skill::AgentSkills>,
    owner_human_id: Option<message_board::HumanId>,
    collaboration_directory: Option<PathBuf>,
    collaboration_codex_home: Option<PathBuf>,
    collaboration_peer_registry_directory: Option<PathBuf>,
    collaboration_antigravity_conversations_directory: Option<PathBuf>,
    personal_settings: Option<switchboard_harness_setup::PersonalSettings>,
    coordination_paths: HostCoordinationPaths,
    router_endpoint: SocketAddr,
    mcp_bind: SocketAddr,
    pub(crate) mcp_stdio_bridge: Option<crate::McpStdioBridge>,
    remote_access: Option<crate::RemoteAccess>,
    port_selection: Option<crate::HostPortSelection>,
    isolated_debug_ports: bool,
    app_server_socket: PathBuf,
    managed_executable: PathBuf,
    external_provider_startups: Vec<crate::ExternalProviderStartup>,
    harness_accounts_v2: bool,
    provider_operation_retention_days: Option<NonZeroU32>,
    own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy,
    deadlines: HostDeadlines,
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    message_system_fixture: Option<crate::HostMessageSystemFixture>,
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    session_key_custody_fixture: Option<HostSessionKeyCustodyFixture>,
}

/// Already-resolved inputs for one host runtime.
pub struct HostConfigInputs {
    /// Router-root-owned coordination artifacts.
    pub coordination_paths: HostCoordinationPaths,
    /// Configured loopback router endpoint.
    pub router_endpoint: SocketAddr,
    pub mcp_bind: SocketAddr,
    /// Conventional socket derived from normal Codex home.
    pub app_server_socket: PathBuf,
    /// Managed Codex executable resolved by the adapter.
    pub managed_executable: PathBuf,
    /// Bounded startup, probe, and operator deadlines.
    pub deadlines: HostDeadlines,
}

impl HostConfig {
    #[must_use]
    pub const fn with_harness_accounts_v2(mut self, enabled: bool) -> Self {
        self.harness_accounts_v2 = enabled;
        self
    }
    #[must_use]
    pub const fn harness_accounts_v2(&self) -> bool {
        self.harness_accounts_v2
    }
    /// Creates a host configuration from values already resolved by the CLI.
    #[must_use]
    pub fn new(inputs: HostConfigInputs) -> Self {
        Self {
            agent_skills: None,
            owner_human_id: None,
            collaboration_directory: None,
            collaboration_codex_home: None,
            collaboration_peer_registry_directory: None,
            collaboration_antigravity_conversations_directory: None,
            personal_settings: None,
            coordination_paths: inputs.coordination_paths,
            router_endpoint: inputs.router_endpoint,
            mcp_bind: inputs.mcp_bind,
            mcp_stdio_bridge: None,
            remote_access: None,
            port_selection: None,
            isolated_debug_ports: false,
            app_server_socket: inputs.app_server_socket,
            managed_executable: inputs.managed_executable,
            external_provider_startups: Vec::new(),
            harness_accounts_v2: false,
            provider_operation_retention_days: None,
            own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy::for_current_build(),
            deadlines: inputs.deadlines,
            #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
            message_system_fixture: None,
            #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
            session_key_custody_fixture: None,
        }
    }
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    #[must_use]
    pub fn with_message_system_fixture(mut self, fixture: crate::HostMessageSystemFixture) -> Self {
        self.message_system_fixture = Some(fixture);
        self
    }

    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    pub(crate) fn message_system_fixture(&self) -> Option<crate::HostMessageSystemFixture> {
        self.message_system_fixture.clone()
    }

    /// Seals this Host's session secrets with an injected Keychain boundary, never the login one.
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    #[must_use]
    pub fn with_session_key_custody_fixture(
        mut self,
        fixture: HostSessionKeyCustodyFixture,
    ) -> Self {
        self.session_key_custody_fixture = Some(fixture);
        self
    }

    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    pub(crate) fn session_key_custody_fixture(&self) -> Option<HostSessionKeyCustodyFixture> {
        self.session_key_custody_fixture.clone()
    }
    #[must_use]
    pub fn with_mcp_stdio_bridge(mut self, bridge: crate::McpStdioBridge) -> Self {
        self.mcp_stdio_bridge = Some(bridge);
        self
    }

    /// The skills that come with this version, for the person's own programs.
    #[must_use]
    pub fn with_agent_skills(mut self, skills: switchboard_agent_skill::AgentSkills) -> Self {
        self.agent_skills = Some(skills);
        self
    }

    #[must_use]
    pub const fn agent_skills(&self) -> Option<&switchboard_agent_skill::AgentSkills> {
        self.agent_skills.as_ref()
    }

    #[must_use]
    pub fn with_owner_human_id(mut self, owner_human_id: message_board::HumanId) -> Self {
        self.owner_human_id = Some(owner_human_id);
        self
    }
    #[must_use]
    pub fn owner_human_id(&self) -> Option<&message_board::HumanId> {
        self.owner_human_id.as_ref()
    }
    #[must_use]
    pub fn with_external_provider_startup(
        mut self,
        startup: crate::ExternalProviderStartup,
    ) -> Self {
        self.external_provider_startups.push(startup);
        self
    }
    #[must_use]
    pub fn external_provider_startups(&self) -> &[crate::ExternalProviderStartup] {
        &self.external_provider_startups
    }
    #[must_use]
    pub const fn provider_operation_retention_days(&self) -> Option<NonZeroU32> {
        self.provider_operation_retention_days
    }
    #[must_use]
    pub const fn with_provider_operation_retention_days(mut self, days: NonZeroU32) -> Self {
        self.provider_operation_retention_days = Some(days);
        self
    }
    #[must_use]
    pub fn with_collaboration_directory(mut self, directory: PathBuf, codex_home: PathBuf) -> Self {
        self.collaboration_codex_home = Some(codex_home);
        self.collaboration_directory = Some(directory);
        self
    }
    /// Selects the existing private peer-registry fixture at Host composition.
    /// Ordinary callers retain the default registry when no override is supplied.
    #[must_use]
    pub fn with_collaboration_peer_registry_directory(mut self, directory: PathBuf) -> Self {
        self.collaboration_peer_registry_directory = Some(directory);
        self
    }

    #[must_use]
    pub fn collaboration_peer_registry_directory(&self) -> Option<&Path> {
        self.collaboration_peer_registry_directory.as_deref()
    }

    /// Selects the interactive Antigravity CLI conversations fixture directory at Host composition.
    /// Ordinary callers retain the default `$HOME/.gemini/antigravity-cli/conversations` path.
    #[must_use]
    pub fn with_collaboration_antigravity_conversations_directory(
        mut self,
        directory: PathBuf,
    ) -> Self {
        self.collaboration_antigravity_conversations_directory = Some(directory);
        self
    }

    #[must_use]
    pub fn collaboration_antigravity_conversations_directory(&self) -> Option<&Path> {
        self.collaboration_antigravity_conversations_directory
            .as_deref()
    }

    /// The person's own settings, which the programs that this Router starts also read. They are
    /// only read here.
    #[must_use]
    pub fn with_personal_settings(
        mut self,
        settings: switchboard_harness_setup::PersonalSettings,
    ) -> Self {
        self.personal_settings = Some(settings);
        self
    }

    /// The configured providers as they are started: each beside the person's own settings.
    #[must_use]
    pub fn provider_launches(&self) -> Vec<crate::ExternalProviderStartup> {
        self.external_provider_startups
            .iter()
            .cloned()
            .map(|startup| startup.with_personal_settings(self.personal_settings.as_ref()))
            .collect()
    }

    #[must_use]
    pub fn collaboration_codex_home(&self) -> Option<&Path> {
        self.collaboration_codex_home.as_deref()
    }
    #[must_use]
    pub fn collaboration_directory(&self) -> Option<&Path> {
        self.collaboration_directory.as_deref()
    }

    /// Returns router-root-owned coordination paths.
    #[must_use]
    pub const fn coordination_paths(&self) -> &HostCoordinationPaths {
        &self.coordination_paths
    }

    /// Returns the configured loopback router endpoint.
    #[must_use]
    pub const fn router_endpoint(&self) -> SocketAddr {
        self.router_endpoint
    }
    #[must_use]
    pub const fn mcp_bind(&self) -> SocketAddr {
        self.mcp_bind
    }

    #[must_use]
    pub const fn with_remote_access(mut self, remote_access: crate::RemoteAccess) -> Self {
        self.remote_access = Some(remote_access);
        self
    }

    #[must_use]
    pub const fn remote_access(&self) -> Option<crate::RemoteAccess> {
        self.remote_access
    }

    /// Captures port authority for status and replacement admission.
    #[must_use]
    pub const fn with_port_selection(mut self, selection: crate::HostPortSelection) -> Self {
        self.port_selection = Some(selection);
        self
    }

    #[must_use]
    pub const fn port_selection(&self) -> Option<crate::HostPortSelection> {
        self.port_selection
    }

    /// Carries the CLI's debug port policy into replacement admission.
    #[must_use]
    pub const fn with_debug_port_isolation(mut self, isolated: bool) -> Self {
        self.isolated_debug_ports = isolated;
        self
    }

    pub(crate) const fn isolated_debug_ports(&self) -> bool {
        self.isolated_debug_ports
    }

    /// Returns the conventional socket derived from normal Codex home.
    #[must_use]
    pub fn app_server_socket(&self) -> &Path {
        &self.app_server_socket
    }

    /// Returns the managed Codex executable resolved by the adapter.
    #[must_use]
    pub fn managed_executable(&self) -> &Path {
        &self.managed_executable
    }

    /// Injects the single local-program verification policy shared by this Host and
    /// every listener it binds.
    #[must_use]
    pub fn with_own_program_policy(
        mut self,
        policy: switchboard_local_peer_auth::OwnProgramPolicy,
    ) -> Self {
        self.own_program_policy = policy;
        self
    }

    #[must_use]
    pub const fn own_program_policy(&self) -> &switchboard_local_peer_auth::OwnProgramPolicy {
        &self.own_program_policy
    }

    /// Returns bounded runtime deadlines.
    #[must_use]
    pub const fn deadlines(&self) -> HostDeadlines {
        self.deadlines
    }
}

/// Inputs for validated host runtime deadlines.
pub struct HostDeadlineInputs {
    /// Compatible router startup convergence.
    pub router_start: Duration,
    /// Native app-server startup convergence.
    pub app_server_start: Duration,
    /// Remote Control convergence after native readiness.
    pub remote_control: Duration,
    /// Pre-spawn native endpoint ownership inspection.
    pub endpoint_inspection: Duration,
    /// One operator request/response exchange.
    pub operator_request: Duration,
}

/// Validated finite runtime bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HostDeadlines {
    router_start: Duration,
    app_server_start: Duration,
    remote_control: Duration,
    endpoint_inspection: Duration,
    operator_request: Duration,
}

impl HostDeadlines {
    /// Returns accepted production startup and control bounds.
    #[must_use]
    pub const fn production() -> Self {
        Self {
            router_start: Duration::from_secs(10),
            app_server_start: Duration::from_secs(10),
            remote_control: Duration::from_secs(10),
            endpoint_inspection: Duration::from_secs(2),
            operator_request: Duration::from_secs(40),
        }
    }

    /// Validates explicit shorter fixture bounds.
    pub fn new(inputs: HostDeadlineInputs) -> Result<Self, HostDeadlineError> {
        if [
            inputs.router_start,
            inputs.app_server_start,
            inputs.remote_control,
            inputs.endpoint_inspection,
            inputs.operator_request,
        ]
        .into_iter()
        .any(|duration| duration.is_zero())
        {
            return Err(HostDeadlineError::Zero);
        }
        Ok(Self {
            router_start: inputs.router_start,
            app_server_start: inputs.app_server_start,
            remote_control: inputs.remote_control,
            endpoint_inspection: inputs.endpoint_inspection,
            operator_request: inputs.operator_request,
        })
    }

    /// Returns the composed router + native + Remote Control startup bound.
    #[must_use]
    pub fn startup_total(self) -> Duration {
        self.router_start
            .saturating_add(self.app_server_start)
            .saturating_add(self.remote_control)
    }

    pub(crate) const fn router_start(self) -> Duration {
        self.router_start
    }

    pub(crate) const fn app_server_start(self) -> Duration {
        self.app_server_start
    }

    pub(crate) const fn remote_control(self) -> Duration {
        self.remote_control
    }

    pub(crate) const fn endpoint_inspection(self) -> Duration {
        self.endpoint_inspection
    }

    pub(crate) const fn operator_request(self) -> Duration {
        self.operator_request
    }
}

/// Invalid runtime deadline configuration.
#[derive(Debug, Error)]
pub enum HostDeadlineError {
    /// Every host deadline must be finite and positive.
    #[error("host runtime deadlines must be greater than zero")]
    Zero,
}

#[cfg(test)]
#[path = "host_configuration_test.rs"]
mod tests;
