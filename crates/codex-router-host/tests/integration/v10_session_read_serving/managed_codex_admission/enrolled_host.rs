//! Startup shared by single-Mac and two-Mac managed Codex journeys.
use super::*;
use std::os::unix::fs::PermissionsExt as _;

/// The service binds router-sessions/<endpoint>.sock below this private root.
pub(super) fn socket_directory() -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    builder
        .prefix("t0241-")
        .permissions(std::fs::Permissions::from_mode(0o700));
    #[cfg(target_os = "macos")]
    return builder
        .tempdir_in("/tmp")
        .expect("short private Host socket directory");
    #[cfg(not(target_os = "macos"))]
    builder.tempdir().expect("private Host socket directory")
}

pub(super) fn fixture_bridge() -> McpStdioBridge {
    McpStdioBridge {
        executable: PathBuf::from("/bin/sh"),
        arguments: vec!["mcp-stdio-bridge".to_owned()],
    }
}

pub(super) struct HostPrograms {
    pub(super) bridge: Option<McpStdioBridge>,
    pub(super) providers: Vec<codex_router_host::ExternalProviderStartup>,
}

impl ManagedCodexStack {
    pub(super) async fn start_enrolled(
        &self,
        enrolled: &Arc<EnrolledFixtureMac>,
        native: &NativeFixture,
        service: &Path,
        root: &Path,
        wire: &WireTap,
        HostPrograms { bridge, providers }: HostPrograms,
    ) -> CollaborationRuntime {
        let acp_enabled = !providers.is_empty();
        let router_root = enrolled.root();
        let export = &native.export;
        let fixture = message_system_fixture(
            enrolled.clone(),
            DialAddress::test_loopback(
                &wire.dial_url(&self.central.url(self.central.organization_id.as_str())),
            )
            .expect("tapped Central link"),
            self.clock.clone(),
        );
        let proofs = LocalOwnerProofAuthority::new(rustix::process::geteuid().as_raw())
            .expect("owner proof authority");
        let mut runtime =
            CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
                CollaborationRuntimeInputs {
                    directory: service.to_owned(),
                    codex_home: router_root.join("codex"),
                    backend_socket: root.join("b.sock"),
                    mcp_bind: ([127, 0, 0, 1], 0).into(),
                    native_schema: Some(export.clone()),
                    peer_registry_directory: Some(router_root.join("peers")),
                    remote_control_server_name: None,
                    owner_human_id: None,
                    mcp_stdio_bridge: bridge,
                },
                providers,
                MessageSystemTestStart {
                    router_root: router_root.to_owned(),
                    message_system: fixture,
                    local_owner_proofs: proofs.verifier(),
                    tailscale: None,
                    session_key_custody: Some(KeychainDataKeyCustody::with_keychain(
                        router_root.join("secrets"),
                        Arc::new(FixtureSessionKey),
                    )),
                },
                self.clock.clone(),
            )
            .await
            .expect("enrolled Host");
        runtime
            .backend_ready(
                EPOCH.to_owned().try_into().expect("backend timestamp"),
                Some(BackendSchemaEvidence {
                    running_executable: export.executable(),
                    export,
                }),
            )
            .await
            .expect("advertised Codex generation");
        use collaboration_contracts::ProviderConversationBackend as _;
        let supervisor = runtime
            .provider_supervisor_for_test()
            .expect("enrolled Host supervises native Codex");
        let endpoint = EndpointRef {
            service_id: runtime.service_id().clone(),
            endpoint_id: "codex-local"
                .to_owned()
                .try_into()
                .expect("native endpoint"),
        };
        let binding = supervisor.binding(&endpoint).expect("native Codex binding");
        assert_eq!(
            binding.transport,
            collaboration_protocol::ProviderTransport::LocalProtocol
        );
        assert_eq!(
            binding.runtime.provider,
            collaboration_protocol::ProviderKind::Codex
        );
        let agents = supervisor.client_start_agents();
        let mut native_agents = agents
            .iter()
            .filter(|a| a.endpoint.endpoint_id == "codex-local");
        let codex = native_agents.next().expect("native Codex start agent");
        assert!(native_agents.next().is_none(), "duplicate native Codex");
        assert_eq!(
            codex.catalogue,
            switchboard_session_payloads::session_client::Catalogue::None
        );
        assert!(codex.models.is_empty());
        assert!(codex.modes.is_empty());
        assert_eq!(
            agents
                .iter()
                .any(|a| a.endpoint.endpoint_id != "codex-local"),
            acp_enabled
        );
        runtime
    }
}
