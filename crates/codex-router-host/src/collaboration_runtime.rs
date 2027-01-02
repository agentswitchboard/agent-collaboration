//! Host-owned composition of public listeners and lifecycle publication.
use crate::BackendPublication;
use crate::RemoteControlServerName;
use collaboration_protocol::{
    EndpointId, EndpointRef, NonEmptyText, ObservationTimestamp, ProviderKind,
    RouterExecutableRelation, SchemaDigest, UuidIdentity,
};
use collaboration_runtime::NativeRelayListener;
use collaboration_runtime::load_installation_peer;
use collaboration_runtime::load_service_identity;
use collaboration_runtime::new_service_uuid;
use std::{io, net::SocketAddr, path::PathBuf};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

pub struct CollaborationRuntimeInputs {
    pub owner_human_id: Option<message_board::HumanId>,
    pub directory: PathBuf,
    pub codex_home: PathBuf,
    pub backend_socket: PathBuf,
    pub mcp_bind: std::net::SocketAddr,
    pub mcp_stdio_bridge: Option<crate::McpStdioBridge>,
    /// An actual executable-bound export, or metadata-only schema admission.
    pub native_schema: Option<std::sync::Arc<codex_native_integration::NativeSchemaExport>>,
    /// Fixture override; normal Host starts read the owner's ~/.claude/sessions.
    pub peer_registry_directory: Option<PathBuf>,
    /// Remote Control machine name observed when this Host started.
    pub remote_control_server_name: Option<RemoteControlServerName>,
}

/// Host-owned startup facts that are not part of the public collaboration runtime inputs.
pub(crate) struct HostCollaborationInputs {
    pub collaboration_runtime: CollaborationRuntimeInputs,
    pub message_roots: Option<HostMessageStartup>,
    pub antigravity_conversations_directory: Option<PathBuf>,
    pub router_proxy_endpoint: SocketAddr,
    pub remote_access: Option<crate::RemoteAccess>,
    pub harness_accounts_v2: bool,
    pub provider_operation_retention_days: Option<std::num::NonZeroU32>,
    pub own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy,
}

mod managed_codex_composition;
mod message_startup;
pub(crate) use message_startup::HostMessageStartup;
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
pub use message_startup::HostMessageSystemFixture;
#[cfg(test)]
pub(crate) use message_startup::v0_message_admission_for_test;

/// Whether `argument` sets the launch flag `flag` (written `--name`) in any
/// form a Go `flag` parser accepts: `-name` or `--name`, alone or `=value`.
fn names_launch_flag(argument: &str, flag: &str) -> bool {
    let name = flag.trim_start_matches('-');
    argument
        .strip_prefix("--")
        .or_else(|| argument.strip_prefix('-'))
        .is_some_and(|rest| rest.split_once('=').map_or(rest, |(key, _)| key) == name)
}

/// Why a launch that switches every permission check off is refused (D1 R19).
pub const FULL_ACCESS_LAUNCH_REFUSAL: &str = "the launch arguments switch every permission check off; full access is refused until the Router can prove the request comes from you (session authentication, D1 R19): remove that argument";

#[cfg(any(test, feature = "test-support"))]
#[derive(Clone)]
pub(crate) struct FixtureBehavior(pub std::sync::Arc<dyn acp_client_runtime::ProviderBehavior>);

#[cfg(any(test, feature = "test-support"))]
impl PartialEq for FixtureBehavior {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Eq for FixtureBehavior {}

#[cfg(any(test, feature = "test-support"))]
impl std::fmt::Debug for FixtureBehavior {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FixtureBehavior")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExternalProviderLaunchBinding {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fixture_behavior: Option<FixtureBehavior>,
    #[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
    pub fixture_principal: Option<String>,
    pub antigravity_root: Option<PathBuf>,
    pub endpoint_id: EndpointId,
    pub label: NonEmptyText,
    pub provider: ProviderKind,
    command_flags: (&'static str, Option<&'static str>),
    pub launch: crate::ExternalProviderLaunch,
    /// Claude only: the owner's cache-warm setting, carried from the settings
    /// file with the startup. Absent means this binding keeps no cache warm.
    pub cache_warm: Option<crate::CacheWarmSetting>,
    /// The owner's work roots from the settings file (D1 R18), already
    /// absolute. Empty means sessions get no work roots beyond their own
    /// folders.
    pub work_roots: Vec<PathBuf>,
    /// The command that carries this agent to the Router's MCP endpoints
    /// over stdio, used only when its hello advertises no HTTP MCP (D84).
    pub mcp_stdio_bridge: Option<acp_client_runtime::McpStdioBridge>,
    /// The person's own settings, which this program reads too. Absent where nobody names them.
    pub personal_settings: Option<std::sync::Arc<switchboard_harness_setup::PersonalSettings>>,
}
impl ExternalProviderLaunchBinding {
    /// Give a scripted ACP peer its own protocol behavior in Host tests.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_fixture_behavior(
        mut self,
        behavior: std::sync::Arc<dyn acp_client_runtime::ProviderBehavior>,
    ) -> Self {
        self.fixture_behavior = Some(FixtureBehavior(behavior));
        self
    }

    /// Sessions of an agent without HTTP MCP reach the Router's MCP
    /// endpoints through `bridge`.
    #[must_use]
    pub fn with_mcp_stdio_bridge(mut self, bridge: acp_client_runtime::McpStdioBridge) -> Self {
        self.mcp_stdio_bridge = Some(bridge);
        self
    }

    #[must_use]
    pub fn with_cache_warm(mut self, setting: crate::CacheWarmSetting) -> Self {
        self.cache_warm = Some(setting);
        self
    }

    /// The work roots sessions this binding starts in auto work in (D1 R18).
    #[must_use]
    pub fn with_work_roots(mut self, work_roots: Vec<PathBuf>) -> Self {
        self.work_roots = work_roots;
        self
    }

    pub fn claude(executable: PathBuf, arguments: Vec<String>) -> Result<Self, &'static str> {
        Self::built_in(ProviderKind::ClaudeCode, executable, arguments)
    }

    pub fn cursor(executable: PathBuf, arguments: Vec<String>) -> Result<Self, &'static str> {
        Self::built_in(ProviderKind::Cursor, executable, arguments)
    }

    pub fn antigravity(executable: PathBuf, arguments: Vec<String>) -> Result<Self, &'static str> {
        Self::built_in(ProviderKind::Antigravity, executable, arguments)
    }

    /// A launch of one built-in agent under its canonical endpoint and label.
    pub fn built_in(
        provider: ProviderKind,
        executable: PathBuf,
        arguments: Vec<String>,
    ) -> Result<Self, &'static str> {
        let profile = crate::built_in_provider_profile::built_in_provider_profile(provider)?;
        if let Some(flag) = profile.full_access_flag
            && arguments
                .iter()
                .any(|argument| names_launch_flag(argument, flag))
        {
            return Err(FULL_ACCESS_LAUNCH_REFUSAL);
        }
        Ok(Self {
            #[cfg(any(test, feature = "test-support"))]
            fixture_behavior: None,
            #[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
            fixture_principal: None,
            command_flags: profile.command_flags,
            antigravity_root: None,
            endpoint_id: EndpointId::try_from(provider.canonical_endpoint_id().to_owned())
                .map_err(|_| "invalid external provider endpoint ID")?,
            label: NonEmptyText::try_from(profile.label.to_owned())?,
            provider,
            launch: crate::ExternalProviderLaunch {
                env_policy: Default::default(),
                persistence_target: acp_client_runtime::ProviderPersistenceTarget::Unspecified,
                executable,
                arguments,
                environment: Vec::new(),
            },
            cache_warm: None,
            work_roots: Vec::new(),
            mcp_stdio_bridge: None,
            personal_settings: None,
        })
    }

    #[must_use]
    pub const fn provider(&self) -> ProviderKind {
        self.provider
    }

    /// The executable a built-in agent's settings entry without one starts.
    #[must_use]
    pub const fn default_executable(provider: ProviderKind) -> &'static str {
        match crate::built_in_provider_profile::built_in_provider_profile(provider) {
            Ok(profile) => profile.default_executable,
            Err(_) => "codex",
        }
    }

    #[must_use]
    pub const fn command_flags(&self) -> (&'static str, Option<&'static str>) {
        self.command_flags
    }
}
pub struct BackendSchemaEvidence<'a> {
    pub running_executable: &'a codex_native_integration::ExecutableIdentity,
    pub export: &'a codex_native_integration::NativeSchemaExport,
}
#[derive(Debug, thiserror::Error)]
pub enum CollaborationFailure {
    #[error("local collaboration listener failed: {0}")]
    LocalListener(#[source] io::Error),
    #[error("private Tailscale exposure failed: {0}")]
    TailnetExposure(#[source] io::Error),
}
pub struct CollaborationRuntime {
    harness_accounts: Option<std::sync::Arc<crate::HarnessAccountsRuntime>>,
    pub(crate) rex_binding: Option<crate::rex_composition::RexHostBinding>,
    clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
    message_system: Option<switchboard_message_system::MessageSystem>,
    owner_human_id: Option<message_board::HumanId>,
    registration: Option<managed_codex_composition::RegistrationSlot>,
    provider_store: Option<
        std::sync::Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
    >,
    #[cfg(any(test, feature = "runtime-test-support"))]
    provider_test_hub: Option<std::sync::Weak<switchboard_session_events::ProviderSessionEventHub>>,
    external_provider_supervisor: Option<std::sync::Arc<crate::ExternalProviderSupervisor>>,
    codex_bearers: std::sync::Arc<collaboration_service::CodexSessionBearerCustody>,
    /// Admits directly opened interactive chats (`codex-router session admit`).
    interactive_admission: Option<
        std::sync::Arc<switchboard_session_registration::InteractiveSessionAdmissionService>,
    >,
    /// Keeps managed provider prompt caches warm (D99); stopped before MessageSystem and supervisor.
    provider_cache_warms: Vec<std::sync::Arc<crate::provider_cache_warm::ProviderCacheWarm>>,
    /// Single worker turning helper turn ends into silent outbox notices (T-0286).
    helper_turn_notifier: Option<collaboration_runtime::helper_turn_notifier::HelperTurnNotifier>,
    helper_turn_notifier_task: Option<tokio::task::JoinHandle<()>>,
    restart_recovery_task: Option<tokio::task::JoinHandle<()>>,
    provider_delivery_route: Option<std::sync::Arc<crate::ProviderAcpDeliveryRoute>>,
    /// The command owner of every provider session (`session-stream/DEL-15`), when this Mac is
    /// enrolled and managed providers run; `mac-cutover/DEL-16` mounts its MCP tools on it.
    session_commands: Option<session_command_composition::SessionCommandRuntime>,
    session_delivery_router: Option<std::sync::Arc<collaboration_runtime::SessionDeliveryRouter>>,
    provider_retention: Option<tokio::task::JoinHandle<()>>,
    #[cfg(test)]
    provider_retention_observation: Option<collaboration_runtime::WorkerObservation>,
    /// Scratch scopes with a Codex session open in this Host.
    open_scratch_scopes: std::sync::Arc<collaboration_runtime::OpenScratchScopes>,
    scratch_sweep: Option<tokio::task::JoinHandle<()>>,
    directory: PathBuf,
    /// The native schema bundle the Host started with, published as the manifest's
    /// `nativeSchemaDigest`.
    native_digest: Option<SchemaDigest>,
    payload_cache: crate::native_schema_cache::NativeSchemaCache,
    service_id: UuidIdentity,
    installation_peer: collaboration_protocol::InstallationPeerId,
    service_epoch: UuidIdentity,
    publication: BackendPublication,
    shutdown: CancellationToken,
    tasks: JoinSet<io::Result<()>>,
    provider_retirement_tasks: JoinSet<io::Result<()>>,
    /// The session-log writer and approval custody's log effects; stopped last.
    session_log: session_log_lifecycle::SessionLogLifecycle,
    manifest: Option<collaboration_runtime::ManifestPublication>,
    collaboration_api: ServedCollaborationApi,
    tailscale_exposure: Option<crate::tailscale_exposure::TailscaleExposure>,
}

impl CollaborationRuntime {
    pub fn harness_accounts(&self) -> Option<&crate::HarnessAccountsRuntime> {
        self.harness_accounts.as_deref()
    }
    /// The central message custody entry when this Host owns Router roots.
    pub fn message_front(&self) -> Option<switchboard_message_system::MessageFront> {
        self.message_system.as_ref().map(|system| system.front())
    }

    /// The latest live observation from the message system.
    pub fn message_status(&self) -> Option<switchboard_message_system::MessageSystemObservation> {
        self.message_system
            .as_ref()
            .map(|system| *system.status().borrow())
    }

    #[cfg(feature = "runtime-test-support")]
    pub async fn attach_provider_events_for_test(
        &self,
        session: message_board::SessionRef,
    ) -> Result<
        collaboration_contracts::SessionEventAttachment,
        collaboration_contracts::SessionEventHubError,
    > {
        use collaboration_contracts::{SessionEventHub as _, SessionEventHubError};

        let hub = self
            .provider_test_hub
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .ok_or(SessionEventHubError::Unavailable)?;
        let store = self
            .provider_store
            .clone()
            .ok_or(collaboration_contracts::SessionEventHubError::Unavailable)?;
        collaboration_service::JoinedSessionEventHub::new(
            hub,
            std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(store)),
        )
        .attach(session)
        .await
    }

    /// Test support: waits until this Host's session log has answered every save handed to it
    /// and has no force in flight. Tests that step the injected clock wait for this before a
    /// step, as real time would have let those saves finish; a save still waiting when the
    /// clock jumps would read as overdue and rightly hold the next turn (R48).
    #[cfg(all(feature = "runtime-test-support", feature = "test-support"))]
    pub async fn until_session_log_idle_for_test(&self) {
        let Some(session_log) = self
            .provider_test_hub
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .and_then(|hub| hub.session_log().cloned())
        else {
            return;
        };
        while !session_log.is_idle() {
            tokio::task::yield_now().await;
        }
    }

    /// The hub's typed items for `session` and every later change, as the hub applied them.
    #[cfg(feature = "runtime-test-support")]
    pub async fn subscribe_provider_typed_items_for_test(
        &self,
        session: message_board::SessionRef,
    ) -> Result<
        switchboard_session_events::TypedItemsAttachment,
        collaboration_contracts::SessionEventHubError,
    > {
        let hub = self
            .provider_test_hub
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .ok_or(collaboration_contracts::SessionEventHubError::Unavailable)?;
        let store = self
            .provider_store
            .clone()
            .ok_or(collaboration_contracts::SessionEventHubError::Unavailable)?;
        collaboration_service::JoinedSessionEventHub::new(
            hub,
            std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(store)),
        )
        .subscribe_typed_items(session)
        .await
    }

    /// The command owner the session command tools call (`session-stream/DEL-15`), when this
    /// Mac is enrolled and managed providers run.
    #[must_use]
    pub fn session_commands(
        &self,
    ) -> Option<&switchboard_session_command_service::SessionCommandService> {
        self.session_commands
            .as_ref()
            .map(session_command_composition::SessionCommandRuntime::service)
    }

    /// Delivery routes share the provider and native resources of this Host run.
    pub fn session_delivery(&self) -> Option<&collaboration_runtime::SessionDeliveryRouter> {
        self.session_delivery_router.as_deref()
    }

    pub(crate) const fn mcp_listen_address(&self) -> std::net::SocketAddr {
        self.collaboration_api.local_address()
    }

    /// The interactive-session admission service, when this Host runs a message system.
    #[must_use]
    pub fn interactive_session_admission(
        &self,
    ) -> Option<std::sync::Arc<switchboard_session_registration::InteractiveSessionAdmissionService>>
    {
        self.interactive_admission.clone()
    }

    #[must_use]
    pub fn owner_human_id(&self) -> Option<&message_board::HumanId> {
        self.owner_human_id.as_ref()
    }

    #[must_use]
    pub fn service_id(&self) -> &UuidIdentity {
        &self.service_id
    }
    #[must_use]
    pub fn installation_peer(&self) -> collaboration_protocol::InstallationPeerId {
        self.installation_peer.clone()
    }
    #[must_use]
    pub fn service_epoch(&self) -> &UuidIdentity {
        &self.service_epoch
    }
}

pub(crate) mod application_composition;
pub(crate) mod approval_startup;
mod broker_composition;
#[path = "collaboration_runtime/collaboration_api_serving.rs"]
mod collaboration_api_serving;
use collaboration_api_serving::{BoundCollaborationApi, ServedCollaborationApi};
#[path = "collaboration_runtime/lifecycle.rs"]
mod lifecycle;
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[path = "collaboration_runtime/message_system_test_start.rs"]
mod message_system_test_start;
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
pub use message_system_test_start::{
    MessageSystemTestStart, TEST_TAILSCALE_HTTPS_PORT, TestTailscaleExposure,
};
#[path = "collaboration_runtime/account_startup.rs"]
mod account_startup;
#[path = "collaboration_runtime/native_backend.rs"]
mod native_backend;
#[path = "collaboration_runtime/provider_session_faces.rs"]
mod provider_session_faces;
#[path = "collaboration_runtime/schema_bundle_retention.rs"]
mod schema_bundle_retention;
#[path = "collaboration_runtime/session_command_composition.rs"]
pub(crate) mod session_command_composition;
#[path = "collaboration_runtime/session_log_lifecycle.rs"]
mod session_log_lifecycle;
#[path = "collaboration_runtime/session_read_composition.rs"]
pub(crate) mod session_read_composition;
#[path = "collaboration_runtime/startup_composition.rs"]
pub(crate) mod startup_composition;

impl Drop for CollaborationRuntime {
    fn drop(&mut self) {
        self.manifest.take();
        self.shutdown.cancel();
        self.session_log.stop_writer();
        let _retire = self.publication.admission_gate().retire();
    }
}

fn create_private_socket_directory(path: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = std::fs::symlink_metadata(path)?;
            if metadata.is_dir() && metadata.permissions().mode() & 0o077 == 0 {
                Ok(())
            } else {
                Err(io::Error::other(
                    "provider socket directory must be private",
                ))
            }
        }
        Err(error) => Err(error),
    }
}

#[path = "collaboration_runtime/agent_skill_startup.rs"]
pub(crate) mod agent_skill_startup;
#[path = "collaboration_runtime/provider_retention.rs"]
mod provider_retention;
#[path = "collaboration_runtime/scratch_sweep.rs"]
pub(crate) mod scratch_sweep;

#[cfg(test)]
#[path = "collaboration_runtime/startup_failure_tests.rs"]
mod startup_failure_tests;

#[cfg(test)]
#[path = "collaboration_runtime/shutdown_ownership_test.rs"]
mod shutdown_ownership_tests;

#[cfg(test)]
#[path = "collaboration_runtime/message_startup_cases.rs"]
mod message_startup_cases;
