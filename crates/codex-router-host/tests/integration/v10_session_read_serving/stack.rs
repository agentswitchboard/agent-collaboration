//! The V10 stack: a real Tokio Central with an active ticket signing key, a Mac enrolled with it
//! whose root is the Host's router root, one session seeded through the real stores,
//! and the Host's collaboration runtime on one injected clock (Lead decision G13), which can be
//! restarted over the same roots.

use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codex_router_host::{
    ChildCommandSpec, CollaborationRuntime, CollaborationRuntimeInputs, HostMessageSystemFixture,
    MessageSystemTestStart, TEST_TAILSCALE_HTTPS_PORT, TestTailscaleExposure,
};
use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody, session_secret_sealer::SessionSecretSealer,
};
use collaboration_central_conformance::session_link_scenarios::{
    SESSION_WORKSPACE, served_workspace_batch, session_workspace_member_batch,
    workspace_member_batch,
};
use collaboration_central_conformance::signin_fixtures::person_link::issue_machine_capability_ticket;
use collaboration_central_conformance::signin_fixtures::{
    ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person,
};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_protocol::{ProviderIdentity, SessionRef};
use router_clock::{ManualClock, RuntimeClock};
use serde_json::json;
use switchboard_central_link::DialAddress;
use switchboard_credentials_store::{CredentialsStore, StoredEnrollmentRowMetadata};
use switchboard_message_custody::custody_task::CustodyTaskEvent;
use switchboard_message_system::test_support::{
    DriverWait, EPOCH, EnrolledFixtureMac, KnownRecipient, LeaseAcquisitions,
    RenewableFixtureRefresh,
};
use switchboard_session_calls::{InspectRequest, ReadContractVersion};
use switchboard_session_store_contracts::ProviderRegistrationAttachment;
use switchboard_ticket_authority::LocalOwnerProofAuthority;
use tokio::sync::{mpsc, watch};
use workspace_ids::{AttachmentGeneration, MachineId, SessionReadAddress};

use super::read_client::{DirectReader, ReadAnswer};
use super::seeded_session::{SeedWorkspaceBinding, seed_registered_session};

#[path = "startup_link.rs"]
mod startup_link;
pub(super) use startup_link::{enroll_mac, enroll_mac_with_refresh};

/// The seeded session's id.
pub(super) const SEEDED_SESSION: &str = "v10-session";

/// The tailnet node the Tailscale stand-in names.
const TAILNET_NODE: &str = "node.example.ts.net";
const SERVE_STATE_FILE: &str = "serve-state.json";

/// The Tailscale CLI stand-in whose foreground Serve succeeds.
const TAILSCALE_SERVE_AGENT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/tailscale-serve-agent.ts"
);

/// The ACP agent a live stack runs at `claude-local`: its lifecycle profile answers new,
/// prompt, close and load, replaying a session's own messages on load.
const BEHAVIOR_AGENT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../acp-client-runtime/tests/support/behavior-agent.ts"
);

/// Seeded and live sessions use this fixed data key across Host restarts.
pub(super) struct FixtureSessionKey;

impl codex_router_secret_store::data_key_custody::KeychainAccess for FixtureSessionKey {
    fn read_secret(
        &self,
        _: &str,
        _: &str,
    ) -> Result<Option<Vec<u8>>, codex_router_secret_store::data_key_custody::KeychainAccessError>
    {
        Ok(Some(vec![0x5a; 32]))
    }

    fn add_secret(
        &self,
        _: &str,
        _: &str,
        _: &[u8],
    ) -> Result<(), codex_router_secret_store::data_key_custody::KeychainAccessError> {
        Err(codex_router_secret_store::data_key_custody::KeychainAccessError::Unavailable)
    }
}

/// What the stack serves beyond loopback.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Exposure {
    LoopbackOnly,
    /// Through the Tailscale CLI stand-in.
    Tailscale,
    /// Through this machine's real Tailscale Serve, on an isolated HTTPS port.
    RealTailscale {
        https_port: std::num::NonZeroU16,
    },
}

pub(super) enum StackSessions {
    Saved,
    SavedAndLiveAgent,
    DailyCommands,
    InteractiveOnly,
}

/// Live link and custody handles captured for tests that step the manual clock across marks.
pub(super) struct V10MacHandles {
    pub(super) events: mpsc::UnboundedReceiver<CustodyTaskEvent>,
    pub(super) refresh: RenewableFixtureRefresh,
    pub(super) lease_acquisitions: watch::Receiver<LeaseAcquisitions>,
    pub(super) driver_waits: watch::Receiver<DriverWait>,
}

/// The Host, its enrolled Mac and Central, one seeded session, and a direct caller.
pub(super) struct V10Stack {
    pub(super) central: MachineLinkFixture,
    runtime: Option<CollaborationRuntime>,
    ticket_ready: watch::Receiver<bool>,
    pub(super) reader: DirectReader,
    pub(super) session: SessionRef,
    pub(super) machine: MachineId,
    enrollment_id: String,
    pub(super) clock: Arc<ManualClock>,
    enrolled: Arc<EnrolledFixtureMac>,
    link: DialAddress,
    router_root: PathBuf,
    session_key_custody: KeychainDataKeyCustody,
    collaboration: PathBuf,
    mcp_bind: std::net::SocketAddr,
    owner_human: message_board::HumanId,
    proofs: LocalOwnerProofAuthority,
    tailscale: Option<TestTailscaleExposure>,
    /// The live agent's receipt file, when the stack runs one at `claude-local`.
    live_agent: Option<PathBuf>,
    /// When true, the message system uses the Host's real recipient directory instead of a stub.
    real_recipients: bool,
    pub(super) mac: Option<V10MacHandles>,
    root: tempfile::TempDir,
}

/// A private directory, owner-only, as the Host requires its roots.
pub(super) fn private_directory(path: &Path) -> PathBuf {
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .expect("private directory");
    path.to_owned()
}

/// Central with the owner's floors, the owner in the session workspace, and a ticket key.
pub(super) async fn central_with_ticket_key(clock: Arc<ManualClock>) -> MachineLinkFixture {
    let central = start_session_link_fixture(clock)
        .await
        .expect("local Central");
    let organization = central
        .host
        .central(&central.organization_id)
        .await
        .expect("organization");
    for floor in [
        json!({"kind":"organization","organizationId":ORGANIZATION,"revision":3,"state":"active","permissionPolicyDigest":POLICY}),
        json!({"kind":"person","organizationId":ORGANIZATION,"personId":OWNER,"subjectId":OWNER_SUBJECT,"revision":4,"state":"active"}),
    ] {
        organization
            .deliver_authorization_revision(&serde_json::from_value(floor).expect("floor"))
            .await
            .expect("authorization floor");
    }
    organization
        .runtime()
        .statement_host()
        .run_batch(session_workspace_member_batch(OWNER))
        .await
        .expect("owner joins the session workspace");
    central
        .activate_ticket_signing_key()
        .await
        .expect("ticket signing key");
    central
}

/// The Mac's link to `central`, on loopback.
pub(super) fn loopback_link(central: &MachineLinkFixture) -> DialAddress {
    DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .expect("loopback link")
}

/// The message system the Host starts: the enrolled Mac's, linked to Central on loopback, on
/// `clock` (the one Central runs on).
pub(super) fn message_system_fixture(
    enrolled: Arc<EnrolledFixtureMac>,
    link: DialAddress,
    clock: Arc<ManualClock>,
) -> HostMessageSystemFixture {
    observed_message_system_fixture(enrolled, link, clock, watch::channel(false).0)
}

pub(super) fn observed_message_system_fixture_with_mode(
    enrolled: Arc<EnrolledFixtureMac>,
    link: DialAddress,
    clock: Arc<dyn RuntimeClock>,
    ticket_ready: watch::Sender<bool>,
    real_recipients: bool,
    mac_handles: Option<Arc<std::sync::Mutex<Option<V10MacHandles>>>>,
) -> HostMessageSystemFixture {
    HostMessageSystemFixture::new(move |_, _, host_recipients, events| {
        let mut events = events.with_ticket_readiness(ticket_ready.clone());
        let observed_custody = if mac_handles.is_some() {
            let (tx, rx) = mpsc::unbounded_channel();
            events = events.with_custody_observer(tx);
            Some(rx)
        } else {
            None
        };
        let enrolled = Arc::clone(&enrolled);
        let link = link.clone();
        let clock = Arc::clone(&clock);
        let mac_handles = mac_handles.clone();
        Box::pin(async move {
            let recipient = if real_recipients {
                host_recipients
            } else {
                Arc::new(KnownRecipient(enrolled.address.session_id.clone()))
            };
            let running = enrolled
                .start_with_events(link, clock, recipient, |_| events)
                .await;
            if let (Some(slot), Some(custody_rx)) = (mac_handles, observed_custody) {
                *slot.lock().expect("mac handle slot") = Some(V10MacHandles {
                    events: custody_rx,
                    refresh: running.refresh,
                    lease_acquisitions: running.lease_acquisitions,
                    driver_waits: running.driver_waits,
                });
            }
            running.system
        })
    })
}

pub(super) fn observed_message_system_fixture(
    enrolled: Arc<EnrolledFixtureMac>,
    link: DialAddress,
    clock: Arc<dyn RuntimeClock>,
    ticket_ready: watch::Sender<bool>,
) -> HostMessageSystemFixture {
    observed_message_system_fixture_with_mode(enrolled, link, clock, ticket_ready, false, None)
}

impl V10Stack {
    pub(super) async fn start() -> Self {
        Self::start_with(Exposure::LoopbackOnly).await
    }

    pub(super) async fn start_with(exposure: Exposure) -> Self {
        Self::start_with_sessions(exposure, StackSessions::Saved).await
    }

    /// A loopback stack that also runs a live agent at `claude-local`, whose sessions are
    /// created, prompted, closed and loaded through the runtime's own supervisor.
    pub(super) async fn start_live() -> Self {
        Self::start_with_sessions(Exposure::LoopbackOnly, StackSessions::SavedAndLiveAgent).await
    }

    /// A live loopback stack wired to the Host's real recipient directory and custody event
    /// observer, so direct-message handover and outbox outcome delivery run end-to-end.
    pub(super) async fn start_live_with_real_recipients() -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
        let mut stack = Self::prepare_sessions(
            Exposure::LoopbackOnly,
            StackSessions::SavedAndLiveAgent,
            clock,
        )
        .await;
        stack.real_recipients = true;
        stack.start_runtime().await;
        stack
    }

    pub(super) async fn start_daily() -> Self {
        Self::start_with_sessions(Exposure::LoopbackOnly, StackSessions::DailyCommands).await
    }

    pub(super) async fn start_client_offers() -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
        let mut stack =
            Self::prepare_sessions(Exposure::LoopbackOnly, StackSessions::DailyCommands, clock)
                .await;
        stack.live_agent = Some(stack.work_directory().join("cursor-offers"));
        stack.start_runtime().await;
        stack
    }

    pub(super) async fn start_mode_offers(endpoint: &str) -> Self {
        use codex_router_host::{ExternalProviderLaunchBinding, ExternalProviderStartup};
        if endpoint == "cursor-local" {
            return Self::start_client_offers().await;
        }
        let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
        let mut stack =
            Self::prepare_sessions(Exposure::LoopbackOnly, StackSessions::DailyCommands, clock)
                .await;
        let arguments = |profile: &str| {
            vec![
                BEHAVIOR_AGENT.to_owned(),
                stack.work_directory().join(profile).display().to_string(),
                profile.to_owned(),
            ]
        };
        let node = node_test_fixture::node_executable().expect("Node");
        let binding = match endpoint {
            "claude-local" => {
                let mut binding =
                    ExternalProviderLaunchBinding::claude(node, arguments("claude-offers"))
                        .expect("scripted Claude");
                codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
                    &stack.router_root,
                    &mut binding.launch.environment,
                )
                .expect("test-owned global Claude executable");
                binding
            }
            "antigravity-local" => {
                let mut binding = ExternalProviderLaunchBinding::antigravity(
                    node,
                    arguments("antigravity-offers"),
                )
                .expect("scripted Antigravity")
                .with_mcp_stdio_bridge(codex_router_host::McpStdioBridge {
                    executable: PathBuf::from("/fixture/bin/codex-router"),
                    arguments: vec!["mcp-stdio-bridge".to_owned()],
                });
                binding
                    .register_fixture_profile(
                        &stack.router_root,
                        uuid::Uuid::from_u128(0x00000000000070008000000000000001),
                    )
                    .await
                    .expect("enroll the fixture profile");
                binding
            }
            _ => panic!("unknown adapter {endpoint}"),
        };
        let (ticket_ready, ready) = watch::channel(false);
        stack.ticket_ready = ready;
        let fixture = observed_message_system_fixture(
            Arc::clone(&stack.enrolled),
            stack.link.clone(),
            stack.clock.clone(),
            ticket_ready,
        );
        let providers = vec![ExternalProviderStartup::Launch(binding)];
        stack
            .start_configured(fixture, providers, stack.clock.clone())
            .await;
        stack
    }

    async fn start_with_sessions(exposure: Exposure, sessions: StackSessions) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
        let mut stack = Self::prepare_sessions(exposure, sessions, clock).await;
        stack.start_runtime().await;
        stack
    }

    async fn prepare_sessions(
        exposure: Exposure,
        sessions: StackSessions,
        clock: Arc<ManualClock>,
    ) -> Self {
        let central = central_with_ticket_key(clock.clone()).await;
        let root = tempfile::Builder::new()
            .prefix("v10-")
            .tempdir_in("/tmp")
            .expect("short root for sockets");
        std::fs::set_permissions(
            root.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .expect("private root");
        let (enrolled, machine) = enroll_mac(
            &central,
            root.path(),
            clock.clone(),
            matches!(sessions, StackSessions::DailyCommands).then(|| OWNER.parse().expect("owner")),
        )
        .await;
        Self::prepare(exposure, sessions, clock, central, root, enrolled, machine).await
    }

    pub(super) async fn prepare(
        exposure: Exposure,
        sessions: StackSessions,
        clock: Arc<ManualClock>,
        central: MachineLinkFixture,
        root: tempfile::TempDir,
        enrolled: EnrolledFixtureMac,
        machine: MachineId,
    ) -> Self {
        let router_root = enrolled.root().to_owned();
        let collaboration = private_directory(&router_root.join("c"));
        let service_id =
            collaboration_runtime::load_service_identity(&collaboration).expect("service id");
        let owner_human = message_board::HumanId::try_from(OWNER.to_owned()).expect("owner");
        let session_key_custody = KeychainDataKeyCustody::with_keychain(
            router_root.join("secrets"),
            Arc::new(FixtureSessionKey),
        );
        let mut credentials =
            CredentialsStore::open_in_directory_with_clock(&router_root, clock.as_ref())
                .await
                .expect("enrolled credentials");
        let StoredEnrollmentRowMetadata::Active {
            organization_id,
            enrollment_id,
            ..
        } = credentials
            .read_enrollment_metadata(&machine)
            .await
            .expect("enrollment metadata")
        else {
            panic!("the seeded session requires an active enrollment");
        };
        assert_eq!(organization_id, central.organization_id.as_str());
        let saved_enrollment_id = enrollment_id.clone();
        let binding = SeedWorkspaceBinding {
            credentials,
            attachment: ProviderRegistrationAttachment {
                machine_id: machine.clone(),
                organization_id: organization_id.parse().expect("organization"),
                enrollment_id: enrollment_id.parse().expect("enrollment"),
                workspace_id: SESSION_WORKSPACE.parse().expect("workspace"),
            },
            sealer: SessionSecretSealer::load(&session_key_custody)
                .await
                .expect("fixture session key"),
        };
        let session = match sessions {
            StackSessions::InteractiveOnly => binding
                .seed_interactive_only(&collaboration, &service_id, clock.as_ref())
                .await
                .expect("interactive credential without a provider record"),
            StackSessions::Saved
            | StackSessions::SavedAndLiveAgent
            | StackSessions::DailyCommands => seed_registered_session(
                &collaboration,
                &service_id,
                SEEDED_SESSION,
                Some(binding),
                ProviderIdentity::Human {
                    human_id: owner_human.clone(),
                },
                clock.clone(),
            )
            .await
            .expect("seeded session"),
        };
        let link = loopback_link(&central);
        let mcp_bind = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|reservation| reservation.local_addr())
            .expect("MCP port");
        let proofs = LocalOwnerProofAuthority::new(rustix::process::geteuid().as_raw())
            .expect("local owner proof key");
        let tailscale = match exposure {
            Exposure::LoopbackOnly => None,
            Exposure::Tailscale => Some(TestTailscaleExposure::StandIn(
                ChildCommandSpec::new(node_test_fixture::node_executable().expect("Node"))
                    .with_arguments([TAILSCALE_SERVE_AGENT])
                    .with_environment("TAILNET_TEST_STATE", root.path().join(SERVE_STATE_FILE)),
            )),
            Exposure::RealTailscale { https_port } => {
                Some(TestTailscaleExposure::Real { https_port })
            }
        };
        Self {
            central,
            runtime: None,
            ticket_ready: watch::channel(false).1,
            reader: DirectReader::loopback(format!("http://{mcp_bind}/mcp/session")),
            session,
            machine,
            enrollment_id: saved_enrollment_id,
            clock,
            enrolled: Arc::new(enrolled),
            link,
            router_root,
            session_key_custody,
            collaboration,
            mcp_bind,
            owner_human,
            proofs,
            tailscale,
            live_agent: match sessions {
                StackSessions::DailyCommands => Some(root.path().join("daily-commands")),
                StackSessions::SavedAndLiveAgent => Some(root.path().join("agent-receipt")),
                _ => None,
            },
            real_recipients: false,
            mac: None,
            root,
        }
    }

    /// Starts the Host's collaboration runtime over the stack's roots: a new Router run.
    pub(super) async fn start_runtime(&mut self) {
        let (ticket_ready, ready) = watch::channel(false);
        self.ticket_ready = ready;
        let mac_slot = self
            .real_recipients
            .then(|| Arc::new(std::sync::Mutex::new(None)));
        let fixture = observed_message_system_fixture_with_mode(
            Arc::clone(&self.enrolled),
            self.link.clone(),
            self.clock.clone(),
            ticket_ready,
            self.real_recipients,
            mac_slot.clone(),
        );
        self.start_runtime_with_fixture(fixture).await;
        self.mac = mac_slot.and_then(|slot| slot.lock().expect("mac handle slot").take());
    }

    async fn start_runtime_with_fixture(&mut self, fixture: HostMessageSystemFixture) {
        self.start_configured(fixture, self.providers(), self.clock.clone())
            .await;
    }

    pub(super) async fn prepare_saved(clock: Arc<ManualClock>) -> Self {
        Self::prepare_sessions(Exposure::LoopbackOnly, StackSessions::Saved, clock).await
    }

    pub(super) async fn start_real_provider(
        clock: Arc<dyn RuntimeClock>,
        provider: codex_router_host::ExternalProviderLaunchBinding,
    ) -> Self {
        // Central's test authority requires a ManualClock. Align its issuance epoch with
        // the real Host clock at setup so the live gate uses a fresh, finite ticket.
        let mut stack = Self::prepare_saved(Arc::new(ManualClock::new(clock.utc_now()))).await;
        let (ticket_ready, ready) = watch::channel(false);
        stack.ticket_ready = ready;
        let fixture = observed_message_system_fixture(
            stack.enrolled.clone(),
            stack.link.clone(),
            clock.clone(),
            ticket_ready,
        );
        let mut providers = stack.providers();
        providers.push(codex_router_host::ExternalProviderStartup::Launch(provider));
        stack.start_configured(fixture, providers, clock).await;
        stack
    }

    async fn start_configured(
        &mut self,
        fixture: HostMessageSystemFixture,
        providers: Vec<codex_router_host::ExternalProviderStartup>,
        clock: Arc<dyn RuntimeClock>,
    ) {
        let inputs = CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: self.collaboration.clone(),
            codex_home: self.router_root.join("codex"),
            backend_socket: self.router_root.join("b.sock"),
            mcp_bind: self.mcp_bind,
            native_schema: None,
            peer_registry_directory: Some(self.router_root.join("peers")),
            remote_control_server_name: None,
            owner_human_id: Some(self.owner_human.clone()),
        };
        let message_start = MessageSystemTestStart {
            router_root: self.router_root.clone(),
            message_system: fixture,
            local_owner_proofs: self.proofs.verifier(),
            tailscale: self.tailscale.clone(),
            session_key_custody: Some(self.session_key_custody.clone()),
        };
        let runtime = if self.real_recipients {
            CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
                inputs,
                providers,
                message_start,
                clock,
            )
            .await
            .expect("authenticated runtime")
        } else {
            CollaborationRuntime::runtime_test_start_with_message_system(
                inputs,
                providers,
                message_start,
                clock,
            )
            .await
            .expect("runtime")
        };
        self.runtime = Some(runtime);
    }

    fn providers(&self) -> Vec<codex_router_host::ExternalProviderStartup> {
        let mut providers = vec![
            codex_router_host::ExternalProviderStartup::unavailable(
                collaboration_protocol::ProviderKind::Cursor,
                "fixture provider is not installed".to_owned(),
                "none needed: the stack reads seeded sessions".to_owned(),
            )
            .expect("unavailable provider"),
        ];
        if let Some(receipt) = &self.live_agent {
            if receipt.ends_with("cursor-offers") {
                let binding = codex_router_host::ExternalProviderLaunchBinding::cursor(
                    node_test_fixture::node_executable().expect("Node"),
                    vec![
                        BEHAVIOR_AGENT.to_owned(),
                        receipt
                            .with_file_name("cursor-offers")
                            .display()
                            .to_string(),
                        "client-offers".into(),
                        "cursor_login".into(),
                    ],
                )
                .expect("scripted Cursor");
                return vec![codex_router_host::ExternalProviderStartup::Launch(binding)];
            }
            let mut binding = codex_router_host::ExternalProviderLaunchBinding::claude(
                node_test_fixture::node_executable().expect("Node"),
                vec![
                    BEHAVIOR_AGENT.to_owned(),
                    receipt.display().to_string(),
                    if receipt.ends_with("daily-commands") {
                        "daily-commands"
                    } else {
                        "lifecycle"
                    }
                    .to_owned(),
                ],
            )
            .expect("live agent launch");
            // A Claude launch starts only when a global `claude` is on its PATH; the stack
            // declares its own, so `claude-local` gets its binding on a machine without Claude
            // Code installed (Linux CI) exactly as on one with it.
            codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
                &self.router_root,
                &mut binding.launch.environment,
            )
            .expect("test-owned global Claude executable");
            if self.real_recipients {
                binding
                    .launch
                    .environment
                    .push(("BEHAVIOR_MCP_HTTP".to_owned(), "1".to_owned()));
                binding
                    .launch
                    .environment
                    .push(("BEHAVIOR_PERSIST_SESSIONS".to_owned(), "1".to_owned()));
            }
            providers.push(codex_router_host::ExternalProviderStartup::Launch(binding));
        }
        providers
    }

    /// The runtime's managed provider supervisor.
    pub(super) fn supervisor(&self) -> Arc<codex_router_host::ExternalProviderSupervisor> {
        self.runtime
            .as_ref()
            .and_then(CollaborationRuntime::provider_supervisor_for_test)
            .expect("a live stack runs a provider supervisor")
    }

    pub(super) fn runtime(&self) -> &CollaborationRuntime {
        self.runtime.as_ref().expect("runtime is running")
    }

    pub(super) fn live_agent_receipt(&self) -> &Path {
        self.live_agent
            .as_deref()
            .expect("live stack has an agent receipt file")
    }

    pub(super) async fn renew_mac_credential(&self) {
        let bearer = self
            .central
            .grant_machine_token(self.machine.as_str(), &self.enrollment_id)
            .await
            .expect("renewed machine bearer");
        self.mac
            .as_ref()
            .expect("real-recipient stack has mac handles")
            .refresh
            .renew(switchboard_machine_enrollment::SecretValue::new(bearer).expect("valid bearer"));
    }

    /// The owner, as the person who requests and approves the stack's operator starts.
    pub(super) fn owner(&self) -> ProviderIdentity {
        ProviderIdentity::Human {
            human_id: self.owner_human.clone(),
        }
    }

    /// A local owner proof for the owner on this Mac, as the owner's `host.sock` request
    /// issues it, under the key this runtime checks.
    pub(super) fn owner_proof(&self) -> String {
        let now_ms = u64::try_from(self.clock.utc_now().timestamp_millis()).expect("after 1970");
        self.proofs
            .issuer()
            .issue(&self.machine, &OWNER.parse().expect("owner"), now_ms)
            .expect("proof")
    }

    /// The router root a live session's working directory sits in.
    pub(super) fn work_directory(&self) -> &Path {
        &self.router_root
    }

    pub(super) fn collaboration_directory(&self) -> &Path {
        &self.collaboration
    }

    /// Stops the runtime and starts it again over the same roots.
    pub(super) async fn restart(&mut self) {
        self.stop().await;
        self.start_runtime().await;
    }

    pub(super) async fn stop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown().await.expect("runtime stops");
        }
    }

    /// The session endpoint reached as through Tailscale Serve: at the address the Host gave
    /// the Serve stand-in, which is not the local listener's, under the tailnet authority
    /// Serve forwards.
    pub(super) fn tailnet_reader(&self) -> DirectReader {
        let authority = format!("{TAILNET_NODE}:{TEST_TAILSCALE_HTTPS_PORT}");
        let served: serde_json::Value =
            serde_json::from_slice(&std::fs::read(self.serve_state()).expect("Serve state"))
                .expect("Serve state JSON");
        let backend =
            served["Foreground"]["fixture-serve"]["Web"][&authority]["Handlers"]["/"]["Proxy"]
                .as_str()
                .expect("the backend Serve forwards to");
        assert_ne!(
            backend,
            format!("http://{}", self.mcp_bind),
            "Serve must not forward to the listener local chats are believed on"
        );
        DirectReader::through_proxy(format!("{backend}/mcp/session"), &authority)
    }

    /// Where the Serve stand-in records what it serves.
    fn serve_state(&self) -> PathBuf {
        self.root.path().join(SERVE_STATE_FILE)
    }

    /// `extra` more workspaces this Mac serves with the owner a member of each, so the owner's
    /// ticket names `extra + 1` workspaces.
    pub(super) async fn give_owner_workspaces(&self, extra: u16) {
        let organization = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .expect("organization");
        for index in 1..=extra {
            let workspace = format!("019f0000-0000-7000-8000-0000000c{index:04x}");
            for batch in [
                served_workspace_batch(&workspace, self.machine.as_str()),
                workspace_member_batch(&workspace, OWNER),
            ] {
                let outcome = organization
                    .runtime()
                    .statement_host()
                    .run_batch(batch)
                    .await
                    .expect("workspace batch ran");
                assert!(
                    matches!(outcome, central_storage::BatchOutcome::Applied { .. }),
                    "workspace {workspace} seeded: {outcome:?}"
                );
            }
        }
    }

    /// The owner's Central-issued workspace capability ticket for this Mac.
    pub(super) async fn owner_ticket(&self) -> String {
        self.owner_issued_ticket().await.token
    }

    /// The owner's ticket as Central issued it, with the workspaces it grants.
    pub(super) async fn owner_issued_ticket(
        &self,
    ) -> central_link_protocol::person_link_rpc::IssuedMachineCapabilityTicket {
        let now = self.clock.utc_now().timestamp();
        let mut owner = Person::owner(ORGANIZATION, now).expect("owner");
        owner.second_factor_at = Some(now - 30);
        let issued = issue_machine_capability_ticket(
            &self.central.client().expect("client"),
            &self.central.url(self.central.organization_id.as_str()),
            &owner,
            now,
            self.machine.clone(),
        )
        .await
        .expect("issuance answered");
        match issued {
            central_link_protocol::person_link_rpc::IssueMachineCapabilityTicketResult::Issued {
                ticket,
            } => ticket,
            central_link_protocol::person_link_rpc::IssueMachineCapabilityTicketResult::Refused {
                reason,
            } => panic!("the owner's ticket was refused: {reason:?}"),
        }
    }

    /// The read address of session `session_id` on this Mac.
    pub(super) fn address_of(&self, session_id: &str) -> SessionReadAddress {
        SessionReadAddress {
            machine_id: self.machine.clone(),
            session_id: session_id.parse().expect("session id"),
            attachment_generation: AttachmentGeneration::INITIAL,
        }
    }

    /// The seeded session's read address.
    pub(super) fn address(&self) -> SessionReadAddress {
        self.address_of(SEEDED_SESSION)
    }

    pub(super) async fn inspect(&self, credential: Option<&str>) -> ReadAnswer {
        let request = InspectRequest {
            address: self.address(),
            read_version: ReadContractVersion::SERVED,
        };
        self.reader
            .call(
                "session_read_inspect",
                &serde_json::to_value(request).expect("inspect request"),
                credential,
            )
            .await
            .expect("inspect exchange")
    }

    async fn wait_for_ticket_feed(&self) {
        self.ticket_ready
            .clone()
            .wait_for(|ready| *ready)
            .await
            .expect("ticket authority feed reached Ready");
    }

    pub(super) async fn inspect_when_ready(&self, credential: &str) -> ReadAnswer {
        self.wait_for_ticket_feed().await;
        let answer = self.inspect(Some(credential)).await;
        assert_ne!(answer.structured()["ending"]["kind"], "unavailable");
        answer
    }
}

#[path = "harness_accounts_discovery.rs"]
mod harness_accounts_discovery;
#[path = "harness_accounts_reopen.rs"]
mod harness_accounts_reopen;

impl V10Stack {
    pub(super) async fn owner_read_only_ticket(&self) -> String {
        self.central
            .read_only_ticket_for_test(OWNER, self.machine.as_str(), SESSION_WORKSPACE)
            .await
            .expect("read-only grant for the enrolled machine")
    }
}
