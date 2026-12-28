//! Shared Two-Mac + real Tokio Central + real Person WS + real ACP + real Hop 1 MCP fixture
//! for `joined_remote_create_stack.rs`.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Joined E2E fixture fails immediately on broken setup preconditions."
)]

#[path = "peer.rs"]
mod peer;
pub(crate) use peer::{EnrolledFixtureKey, claude_binding, peer_launch, provider_binding};
pub(super) use peer::{
    captured_token_for, captured_tokens_for, clear_claude_peers, post_mcp_http,
    seed_unreadable_claude_peer, seed_writable_claude_peer,
};
#[path = "fixture_approvals.rs"]
mod approvals;
#[path = "fixture_controls.rs"]
mod controls;
#[path = "fixture_link_kinds.rs"]
mod link_kinds;
#[path = "ws_wire_tap.rs"]
mod wire_tap;
pub(super) use approvals::RecordingClaudePeerWriter;
use approvals::{CountedProofs, NoticeHold, NoticePauses, PromptTap, SwitchableOwnership};
use link_kinds::LinkKinds;
pub(super) use wire_tap::WireLog;
pub(crate) use wire_tap::{RegistrationHold, WireTap};

use std::{net::SocketAddr, path::Path, sync::Arc};

use acp_client_runtime::{McpHttpServer, ProviderModelPicker};
use central_link_protocol::session_create_rpc::{
    CreateRemoteSessionReply, CreateRemoteSessionRequest,
};
use central_person_link_client::test_support::{
    fixture_authority::FixturePerson, fixture_signin::ApprovalSignIn,
};
use codex_router_host::{
    ExternalProviderRuntime, ExternalProviderSupervisor, HostInteractiveSessionBearers,
};
use codex_router_secret_store::data_key_custody::KeychainDataKeyCustody;
use collaboration_central_conformance::{
    session_link_scenarios::{SESSION_WORKSPACE, session_workspace_member_batch},
    signin_fixtures::{
        ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person, SESSION,
        person_link::{LinkRoute, client_link_bearer},
    },
};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_mcp::{
    CollaborationApiConfig, CollaborationApiListener, FixedRouterExecutableRelation,
    collaboration_api_router, serve_collaboration_api,
    test_support::{ServedCollaborationApi, TestServeOptions},
};
use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, EndpointRef, OperationId, ProviderIdentity,
    ProviderRequestedPolicy, ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess,
    RouterExecutableRelation, SessionId, SessionRef,
};
use collaboration_service::{ApplicationFixture, SessionMcpTokenRegistry};
use peer::endpoint_description;
use router_clock::ManualClock;
use serde_json::json;
use switchboard_central_link::DialAddress;
use switchboard_message_system::{
    CloseReport,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient, RunningFixtureMac},
};
use switchboard_session_registration::{
    InteractiveSessionAdmissionService, InteractiveSessionCredentials, OperatorWorkspaceSelection,
    ProviderStartAuthority, SessionAdmissionPushWake,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderRegistrationState;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use workspace_ids::{CentralSessionId, MachineId, WorkspaceId};

pub(super) const MAC_B_OWNER_HUMAN_ID: &str = "mac-b-real-owner";

pub(super) struct MacNode {
    pub(super) machine_id: MachineId,
    pub(super) endpoint: EndpointRef,
    pub(super) enrolled: EnrolledFixtureMac,
    pub(super) mac: RunningFixtureMac,
    pub(super) supervisor: Arc<ExternalProviderSupervisor>,
    pub(super) store: Arc<Mutex<ProviderOperationStore>>,
    pub(super) mcp_tokens: Arc<SessionMcpTokenRegistry>,
    pub(super) router_root: std::path::PathBuf,
    pub(super) credentials: Arc<Mutex<switchboard_credentials_store::CredentialsStore>>,
    pub(super) interactive_sessions: Arc<std::sync::OnceLock<InteractiveSessionCredentials>>,
    pub(super) interactive: Arc<InteractiveSessionAdmissionService>,
    /// What a restarted Host composes again: the session key custody, the one clock and
    /// the collaboration application its MCP listener serves.
    pub(super) custody: KeychainDataKeyCustody,
    pub(super) clock: Arc<ManualClock>,
    application: collaboration_service::CollaborationApplication,
    pub(super) mcp_addr: SocketAddr,
    /// A CLI service directory served on its owner socket with the same Hop 1
    /// authenticator. It lives under a short per-user temp root, apart from `router_root`,
    /// because a Unix socket path is limited to `SUN_LEN`.
    pub(super) service_directory: std::path::PathBuf,
    served_api: ServedCollaborationApi,
    _service_root: tempfile::TempDir,
    pub(super) capture_path: std::path::PathBuf,
    /// Where the scripted peer reports each prompt; nothing listens until a case asks.
    prompt_tap_path: std::path::PathBuf,
    /// A hold in front of the Host's approval-notice port; open unless a case closes it.
    pub(super) notice_hold: Arc<NoticeHold>,
    /// The pause points inside the Host's notice port behind the hold; open unless armed.
    pub(super) notice_pauses: Arc<NoticePauses>,
    /// The same notice port the link delivers to, so a case can offer it a notice again.
    pub(super) notice_port:
        Arc<dyn switchboard_message_system::approval_notice_driver::ApprovalNoticeDeliveryPort>,
    /// Case-controlled live-ownership check and real Claude peer registry folder + recording
    /// writer wired through the one shared composite assembly.
    pub(super) ownership: Arc<SwitchableOwnership>,
    pub(super) peer_registry_dir: std::path::PathBuf,
    pub(super) claude_writer: Arc<RecordingClaudePeerWriter>,
    /// Every session-proof lookup the approval unit made.
    pub(super) proof_lookups: Arc<CountedProofs>,
    /// The tap this Mac dials Central through: every frame of its one shared link.
    pub(super) wire: WireTap,
    /// The create hold, ending bridge and schedule starts beside the notice lane.
    pub(super) kinds: LinkKinds,
    pub(super) root: tempfile::TempDir,
    api_shutdown: CancellationToken,
    api_task: tokio::task::JoinHandle<std::io::Result<()>>,
}

struct MacStartOptions<'a> {
    service_folder: &'a str,
    admission_push: Option<Arc<SessionAdmissionPushWake>>,
    drop_vocabulary_header: bool,
    all_providers: bool,
}

impl MacNode {
    async fn start(
        central: &MachineLinkFixture,
        clock: Arc<ManualClock>,
        name: &str,
        grant_req_id: &str,
        service_uuid: &str,
        epoch_uuid: &str,
        options: MacStartOptions<'_>,
    ) -> Self {
        let MacStartOptions {
            service_folder,
            admission_push,
            drop_vocabulary_header,
            all_providers,
        } = options;
        let enrolled = EnrolledFixtureMac::enroll(
            central.root_path(),
            name,
            clock.clone(),
            central.organization_id.as_str().parse().unwrap(),
            |machine| async move {
                let (enrollment, token) = central
                    .grant_machine(machine.as_str(), grant_req_id)
                    .await
                    .unwrap();
                (
                    enrollment.parse().unwrap(),
                    switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
                )
            },
        )
        .await;
        central
            .allow_session_workspace(enrolled.address.machine_id.as_str())
            .await
            .unwrap();

        let machine_id = enrolled.address.machine_id.clone();
        let router_root = enrolled.root().to_owned();
        let custody = KeychainDataKeyCustody::with_keychain(
            enrolled.root().join("secrets"),
            Arc::new(EnrolledFixtureKey),
        );
        let root = tempfile::tempdir().unwrap();
        let capture_path = root.path().join("acp-capture.jsonl");
        let prompt_tap_path = root.path().join("prompts.sock");
        assert_ne!(
            service_uuid,
            machine_id.as_str(),
            "Host ServiceId must be distinct from Central MachineId"
        );
        let binding = claude_binding(service_uuid, epoch_uuid);
        let endpoint = binding.endpoint.clone();
        let store = Arc::new(Mutex::new(
            ProviderOperationStore::open(&root.path().join("provider.sqlite"))
                .await
                .unwrap(),
        ));
        let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
            clock.clone(),
            std::sync::Arc::new(collaboration_service::StoreRegistrationScopeLookup::new(
                std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
                    store.clone(),
                )),
            )),
        ));
        let tcp_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mcp_addr = tcp_listener.local_addr().unwrap();
        let mcp_session_url = format!("http://{mcp_addr}/mcp/session");
        let mut provider_bindings = Vec::new();
        let mut endpoint_descriptions = Vec::new();
        let mut registered_endpoints = Vec::new();
        let providers: &[collaboration_protocol::ProviderKind] = if all_providers {
            &collaboration_protocol::ProviderKind::ALL
        } else {
            &[collaboration_protocol::ProviderKind::ClaudeCode]
        };
        for &provider in providers {
            let p_binding = provider_binding(service_uuid, epoch_uuid, provider);
            let p_runtime = ExternalProviderRuntime::initialize_with_mcp_http(
                peer_launch(&capture_path, &prompt_tap_path),
                ProviderModelPicker::Standard,
                vec![McpHttpServer::new(
                    "router-session",
                    mcp_session_url.clone(),
                )],
                Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
                    acp_provider_adapters::ClaudeSkillSource::Annotated,
                )),
                clock.clone(),
            )
            .await
            .unwrap();
            registered_endpoints.push(p_binding.endpoint.clone());
            endpoint_descriptions.push(endpoint_description(&p_binding));
            let mut ext_binding = p_runtime.into_binding(p_binding);
            if provider == collaboration_protocol::ProviderKind::Antigravity {
                codex_router_host::attach_single_antigravity_profile_for_test(
                    &mut ext_binding,
                    root.path(),
                    clock.clone(),
                )
                .await
                .unwrap();
            }
            provider_bindings.push(ext_binding);
        }

        let mcp_tokens = Arc::new(SessionMcpTokenRegistry::new());
        let supervisor = Arc::new(
            ExternalProviderSupervisor::new_with_mcp_tokens_for_test(
                provider_bindings,
                store.clone(),
                hub,
                clock.clone(),
                mcp_tokens.clone(),
            )
            .unwrap(),
        );

        let wire = if drop_vocabulary_header {
            WireTap::start_dropping_vocabulary_header(&central.origin()).await
        } else {
            WireTap::start(&central.origin()).await
        };
        let dial = DialAddress::test_loopback(
            &wire.dial_url(&central.url(central.organization_id.as_str())),
        )
        .unwrap();
        let (kinds, executors) =
            LinkKinds::compose(supervisor.remote_create_executor(), clock.clone());
        let approval_link = kinds.approval_link.clone();
        // As the Host composes it: the real composite notice port reads `credentials.sqlite`
        // once opened, checks awake tiers first, and wakes sleeping managed sessions over a
        // `Weak` provider store.
        let notice_credentials = Arc::new(std::sync::OnceLock::new());
        let notice_pauses = NoticePauses::open();
        let ownership = SwitchableOwnership::not_live();
        let peer_registry_dir = root.path().join("claude-peers");
        std::fs::create_dir_all(&peer_registry_dir).unwrap();
        let claude_writer = RecordingClaudePeerWriter::new();
        let (notice_port, notice_hold) = approvals::held_notice_port(
            codex_router_host::composite_approval_notice_delivery_port_for_test(
                codex_router_host::CompositeApprovalNoticeTestConfig {
                    machine: machine_id.clone(),
                    credentials: notice_credentials.clone(),
                    supervisor: supervisor.clone(),
                    store: Arc::downgrade(&store),
                    ownership: ownership.clone(),
                    pauses: Some(notice_pauses.clone()),
                    codex: None,
                    claude_registry_dir: peer_registry_dir.clone(),
                    claude_writer: Some(claude_writer.clone()),
                    fallback: None,
                },
            )
            .unwrap(),
        );
        let notice_port_for_cases = Arc::clone(&notice_port);
        let mac = enrolled
            .start_with_events(
                dial,
                clock.clone(),
                Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
                move |events| {
                    let events = events
                        .with_remote_create_executor(executors.remote_create)
                        .with_approval_notice_delivery(notice_port)
                        .with_approval_link(approval_link)
                        .with_schedule_run_executor(executors.schedule_runs);
                    match admission_push {
                        Some(wake) => events.with_session_admission_approved(wake),
                        None => events,
                    }
                },
            )
            .await;

        // One `credentials.sqlite` per Router root, beside the enrollment, as in production.
        let credentials = Arc::new(tokio::sync::Mutex::new(
            switchboard_credentials_store::CredentialsStore::open_in_directory(&router_root)
                .await
                .unwrap(),
        ));
        let _installed = notice_credentials.set(credentials.clone());
        supervisor.require_central_start_authority_for_test(
            store.clone(),
            mac.system.central_calls(),
            custody.clone(),
            credentials.clone(),
            root.path(),
        );
        supervisor
            .start_central_registration_reconciliation_for_test(mac.system.status())
            .await;
        let (approvals, proof_lookups) = approvals::approval_operations(
            &mac,
            &supervisor,
            machine_id.clone(),
            registered_endpoints,
            store.clone(),
            clock.clone(),
        );
        let interactive_sessions = Arc::new(std::sync::OnceLock::new());
        let _installed = interactive_sessions.set(InteractiveSessionCredentials::new(
            mac.system.central_calls(),
            custody.clone(),
            credentials.clone(),
            Some(store.clone()),
            clock.clone(),
        ));
        let interactive = Arc::new(InteractiveSessionAdmissionService::new(
            interactive_sessions.clone(),
            Arc::new(HostInteractiveSessionBearers::new(
                mcp_tokens.clone(),
                router_root.clone(),
            )),
            endpoint.service_id.clone(),
            tokio_util::sync::CancellationToken::new(),
        ));
        // As Host startup does before the MCP endpoints serve: no interactive credential
        // proves anything until every stored one is bearer-required.
        interactive.reload_bearers().await.unwrap();

        // A short per-user temp root keeps the served socket's path within SUN_LEN.
        let scratch = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("tmp");
        // A nested checkout TMPDIR can leave too little room for /api/control.sock.
        // Keep the private directory in the same checkout, one level higher.
        let service_root = if std::env::temp_dir().starts_with(&scratch) {
            tempfile::Builder::new()
                .prefix("")
                .tempdir_in(scratch)
                .unwrap()
        } else {
            tempfile::Builder::new().prefix("cr").tempdir().unwrap()
        };
        // The CLI reads its caller's token beside the service directory, under an owner-only root.
        std::fs::set_permissions(
            service_root.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let service_directory = service_root.path().join(service_folder);
        std::fs::create_dir_all(&service_directory).unwrap();
        std::fs::set_permissions(
            &service_directory,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let served_api = ServedCollaborationApi::start_with(
            &service_directory,
            ApplicationFixture::new(
                &String::from(binding.endpoint.service_id.clone()),
                &String::from(binding.generation.service_epoch.clone()),
            )
            .unwrap()
            .with_clock(clock.clone())
            .with_provider_conversation_backend(supervisor.clone())
            .with_endpoints(endpoint_descriptions.clone())
            .unwrap()
            .build()
            .with_approvals(approvals.clone()),
            TestServeOptions {
                mcp_token_authenticator: Some(mcp_tokens.clone()),
                ..TestServeOptions::default()
            },
        )
        .unwrap();
        let application = ApplicationFixture::new(
            &String::from(binding.endpoint.service_id.clone()),
            &String::from(binding.generation.service_epoch.clone()),
        )
        .unwrap()
        .with_clock(clock.clone())
        .with_provider_conversation_backend(supervisor.clone())
        .with_endpoints(endpoint_descriptions)
        .unwrap()
        .build()
        .with_approvals(approvals);
        let api_shutdown = CancellationToken::new();
        let api_config = CollaborationApiConfig {
            application: application.clone(),
            service_directory: root.path().to_path_buf(),
            native_definitions: None,
            router_executable_check: Arc::new(FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            mcp_token_authenticator: Some(mcp_tokens.clone()),
            session_read: None,
            concurrent_requests: 32,
            shutdown: api_shutdown.clone(),
        };
        let router = collaboration_api_router(
            &api_config,
            CollaborationApiListener::LoopbackTcp {
                allow_switchboard_ticket: true,
                address: mcp_addr,
            },
        );
        let api_task = tokio::spawn(serve_collaboration_api(
            tcp_listener,
            router,
            api_shutdown.clone(),
        ));

        Self {
            machine_id,
            endpoint,
            enrolled,
            mac,
            supervisor,
            store,
            mcp_tokens,
            router_root,
            credentials,
            interactive_sessions,
            interactive,
            custody,
            clock,
            application,
            mcp_addr,
            service_directory,
            served_api,
            _service_root: service_root,
            capture_path,
            prompt_tap_path,
            notice_hold,
            notice_pauses,
            notice_port: notice_port_for_cases,
            ownership,
            peer_registry_dir,
            claude_writer,
            proof_lookups,
            wire,
            kinds,
            root,
            api_shutdown,
            api_task,
        }
    }

    pub(super) async fn start_operator_session(
        &self,
        operation_id: &str,
        workspace_id: WorkspaceId,
        work_dir: &Path,
    ) -> (SessionRef, CentralSessionId, String) {
        self.start_operator_session_on(self.endpoint.clone(), operation_id, workspace_id, work_dir)
            .await
    }

    pub(super) async fn start_operator_session_on(
        &self,
        endpoint: EndpointRef,
        operation_id: &str,
        workspace_id: WorkspaceId,
        work_dir: &Path,
    ) -> (SessionRef, CentralSessionId, String) {
        let op_id = OperationId::try_from(operation_id.to_owned()).unwrap();
        let caller = ProviderIdentity::Session(SessionRef {
            endpoint: endpoint.clone(),
            session_id: SessionId::try_from("owner-bootstrap".to_owned()).unwrap(),
        });
        let request = ConversationCreateRequest {
            operation_id: op_id.clone(),
            endpoint,
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from(
                work_dir.to_string_lossy().into_owned(),
            )
            .unwrap(),
            created_by: caller.clone(),
            approver: caller,
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WorkspaceWrite,
            },
            settings: Some(ProviderRequestedSettings {
                mode: Some("acceptEdits".to_owned()),
                model: None,
                effort: None,
                fast: None,
            }),
            work_roots: Vec::new(),
            target_machine_id: None,
            full_access_approval_id: None,
        };
        let admitted = self
            .supervisor
            .admit_fixture_start_for_test(
                request,
                ProviderStartAuthority::Operator {
                    workspace: OperatorWorkspaceSelection::Named(workspace_id),
                },
            )
            .unwrap_or_else(|e| panic!("admit operator session: {}", e.message()));
        self.supervisor
            .create_admitted_for_test(admitted)
            .await
            .unwrap();
        let waited = self
            .supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id: op_id,
                timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(15).unwrap(),
            })
            .await
            .unwrap();
        let ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } = waited.output
        else {
            panic!("expected Created settlement");
        };
        let state = self
            .store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap();
        let Some(ProviderRegistrationState::Registered { binding, .. }) = state else {
            panic!("expected registered provider session");
        };
        let session_str = String::from(target.session_id.clone());
        let token = captured_token_for(&self.capture_path, &session_str);
        (target, binding.central_session_id, token)
    }

    /// Starts listening for the scripted peer's prompts: from now on each prompt waits for the
    /// case to release it.
    pub(super) fn prompt_tap(&self) -> PromptTap {
        PromptTap::listen(&self.prompt_tap_path)
    }

    /// The real composite notice port over this Mac's supervisor, store, and credentials,
    /// without the fixture's `NoticeHold`.
    pub(super) fn composite_notice_port_without_hold(
        &self,
    ) -> Arc<dyn switchboard_message_system::approval_notice_driver::ApprovalNoticeDeliveryPort>
    {
        let credentials = Arc::new(std::sync::OnceLock::new());
        let _installed = credentials.set(Arc::clone(&self.credentials));
        codex_router_host::composite_approval_notice_delivery_port_for_test(
            codex_router_host::CompositeApprovalNoticeTestConfig {
                machine: self.machine_id.clone(),
                credentials,
                supervisor: Arc::clone(&self.supervisor),
                store: Arc::downgrade(&self.store),
                ownership: self.ownership.clone(),
                pauses: None,
                codex: None,
                claude_registry_dir: self.peer_registry_dir.clone(),
                claude_writer: Some(self.claude_writer.clone()),
                fallback: None,
            },
        )
        .unwrap()
    }

    async fn close(self) -> tempfile::TempDir {
        self.api_shutdown.cancel();
        let _ = self.api_task.await;
        self.served_api.stop().await.unwrap();
        self.supervisor.shutdown().await.unwrap();
        assert_eq!(self.mac.system.close().await, CloseReport::Closed);
        self.root
    }
}

pub(super) struct TwoMacRemoteCreateStack {
    pub(super) clock: Arc<ManualClock>,
    pub(super) central: MachineLinkFixture,
    pub(super) signin: ApprovalSignIn,
    pub(super) mac_a: MacNode,
    pub(super) mac_b: MacNode,
    pub(super) workspace_a: WorkspaceId,
}

impl TwoMacRemoteCreateStack {
    pub(super) async fn start() -> Self {
        Self::start_with_options("api", None, false, false).await
    }

    pub(super) async fn start_with_all_providers() -> Self {
        Self::start_with_options("api", None, false, true).await
    }

    pub(super) async fn start_without_mac_vocabulary_header() -> Self {
        Self::start_with_options("api", None, true, false).await
    }

    pub(super) async fn start_for_cli() -> Self {
        // The compiled client discovers tokens only beside this exact directory.
        Self::start_with_options("agent-communication", None, false, false).await
    }

    pub(super) async fn start_with_admission_push(wake: Arc<SessionAdmissionPushWake>) -> Self {
        Self::start_with_options("api", Some(wake), false, false).await
    }

    async fn start_with_options(
        service_folder: &str,
        admission_push: Option<Arc<SessionAdmissionPushWake>>,
        drop_mac_a_vocabulary_header: bool,
        all_providers_on_mac_a: bool,
    ) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let runtime = central
            .host
            .central(&central.organization_id)
            .await
            .unwrap();
        for floor in [
            json!({"kind":"organization", "organizationId":ORGANIZATION, "revision":3,
                "state":"active", "permissionPolicyDigest":POLICY}),
            json!({"kind":"person", "organizationId":ORGANIZATION, "personId":OWNER,
                "subjectId":OWNER_SUBJECT, "revision":4, "state":"active"}),
        ] {
            runtime
                .deliver_authorization_revision(&serde_json::from_value(floor).unwrap())
                .await
                .unwrap();
        }
        // The Owner creates sessions only in a workspace they joined (DEL-04).
        runtime
            .runtime()
            .statement_host()
            .run_batch(session_workspace_member_batch(OWNER))
            .await
            .unwrap();
        let fixture_owner = FixturePerson {
            organization: ORGANIZATION,
            person: OWNER,
            subject: OWNER_SUBJECT,
            policy: POLICY,
            session: SESSION,
        };
        let signin =
            ApprovalSignIn::start(clock.clone(), central.origin(), fixture_owner, |now, _| {
                // Owner CreateSession requires the Owner-only `workspace:joinAny` (DEL-04).
                let mut person = Person::witnessing_owner(ORGANIZATION, now).unwrap();
                person.second_factor_at = Some(now - 30);
                client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
            })
            .await;
        let mac_a = MacNode::start(
            &central,
            clock.clone(),
            "remote-create-mac-a",
            "019f0000-0000-7000-8000-00000000ca01",
            "019c0000-0000-7000-8000-00000000a101",
            "019c0000-0000-7000-8000-00000000e001",
            MacStartOptions {
                service_folder,
                admission_push,
                drop_vocabulary_header: drop_mac_a_vocabulary_header,
                all_providers: all_providers_on_mac_a,
            },
        )
        .await;
        let mac_b = MacNode::start(
            &central,
            clock.clone(),
            "remote-create-mac-b",
            "019f0000-0000-7000-8000-00000000cb01",
            "019c0000-0000-7000-8000-00000000b202",
            "019c0000-0000-7000-8000-00000000e002",
            MacStartOptions {
                service_folder,
                admission_push: None,
                drop_vocabulary_header: false,
                all_providers: false,
            },
        )
        .await;
        mac_b.supervisor.set_owner_human_id_for_test(
            message_board::HumanId::try_from(MAC_B_OWNER_HUMAN_ID.to_owned()).unwrap(),
        );
        Self {
            clock,
            central,
            signin,
            mac_a,
            mac_b,
            workspace_a: SESSION_WORKSPACE.parse().unwrap(),
        }
    }

    pub(super) async fn owner_create(
        &self,
        request: CreateRemoteSessionRequest,
    ) -> CreateRemoteSessionReply {
        let mut client = self.signin.client();
        client.create_remote_session(request).await.unwrap()
    }

    pub(super) fn owner_request(
        op_id: &str,
        target_machine_id: MachineId,
        workspace_id: Option<WorkspaceId>,
        work_dir: &Path,
        mode: &str,
        delegate: bool,
    ) -> CreateRemoteSessionRequest {
        CreateRemoteSessionRequest {
            operation_id: op_id.to_owned(),
            target_machine_id,
            workspace_id,
            agent_program: fleet_identity_protocol::HarnessKind::Claude,
            working_directory: work_dir.to_string_lossy().into_owned(),
            access: central_link_protocol::session_create_rpc::RemoteSessionAccess::WorkspaceWrite,
            mode: mode.to_owned(),
            model: None,
            effort: None,
            fast: None,
            work_roots: Vec::new(),
            caller_session: None,
            delegate,
        }
    }

    pub(super) async fn close(self) {
        drop(self.close_preserving_mac_a_root().await);
    }

    /// Keep the files for a cold start after both Hosts and Central have stopped.
    pub(super) async fn close_preserving_mac_a_root(self) -> tempfile::TempDir {
        let root = self.mac_a.close().await;
        drop(self.mac_b.close().await);
        self.signin.close().await;
        self.central.close().await.unwrap();
        root
    }
}
