//! Real local Central (`TokioWorkspaceHost`) + real DEL-13 WS link + real `ProviderSessionRegistration`
//! + real `ApprovalCustodyService` + real `AgentSessionClient` fixture for DEL-12 Issue 5 proofs.

#![expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "integration test fixtures fail directly on unexpected wire or Central state"
)]

use std::sync::{Arc, OnceLock};

#[path = "agent_fixture.rs"]
mod agent_fixture;
pub(super) use agent_fixture::{
    NoopSink, PlainBehavior, RefusalPolicy, ScriptedAgent, WirePayloads,
};

use acp_client_runtime::{
    AgentSessionClient, approval_bridge::AcpApprovalCustodyAttachment,
    approval_bridge_support::RecordedUnansweredAsks,
};
use approval_request_protocol::{
    ApprovalListFilter, ApprovalListReply, ApprovalReadReply, RequestSummary,
};
use central_person_link_client::{
    PersonLinkClient,
    test_support::{fixture_authority::FixturePerson, fixture_signin::ApprovalSignIn},
};
use codex_router_host::{ComposedApprovalCore, compose_approval_core};
use codex_router_secret_store::data_key_custody::{
    KeychainAccess, KeychainAccessError, KeychainDataKeyCustody,
};
use collaboration_central_conformance::{
    session_link_scenarios::{SESSION_WORKSPACE, session_workspace_member_batch},
    signin_fixtures::{
        ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person, SESSION,
        person_link::{LinkRoute, client_link_bearer},
    },
};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_protocol::{
    ConversationCreateRequest, OperationId, ProviderRequestedPolicy, ProviderWorkingDirectory,
    RouterAccess, SessionRef,
};
use provider_session_machines::{
    SessionGeneration, session_owner::OwnerIncarnation, session_turn_machine::TurnId,
};
use router_clock::{ManualClock, RuntimeClock};
use serde_json::{Value, json};
use switchboard_approval_custody::{ApprovalSessionRecordPort as _, SessionOwnerApprovalBindings};
use switchboard_central_link::DialAddress;
use switchboard_harness_contracts::{RequestPolicy, TransportRun, TurnMembership};
use switchboard_message_system::{
    ApprovalLinkBridge, CloseReport,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient, RunningFixtureMac},
};
use switchboard_session_registration::{
    ApprovalSessionRecord, OperatorWorkspaceSelection, ProviderSessionRegistration,
    ProviderStartAuthority,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use workspace_ids::{ApprovalRequestId, CentralSessionId, RouterRunId, WorkspaceId};

pub(super) const AGENT_SESSION: &str = "del12-e2e-session";
pub(super) const UNBOUND_SESSION: &str = "del12-unbound-session";

pub(super) fn deterministic_turn_id(seq: u64) -> TurnId {
    TurnId(uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        1_735_689_600 + seq,
        0,
    )))
}

struct FixtureKeychain;
impl KeychainAccess for FixtureKeychain {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        Ok(Some(vec![0x71; 32]))
    }
    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}

pub(super) struct JoinedApprovalStack {
    pub(super) central: MachineLinkFixture,
    pub(super) signin: ApprovalSignIn,
    pub(super) enrolled: EnrolledFixtureMac,
    pub(super) mac: RunningFixtureMac,
    pub(super) clock: Arc<ManualClock>,
    pub(super) workspace: WorkspaceId,
    pub(super) core: ComposedApprovalCore,
    pub(super) owner_bindings: SessionOwnerApprovalBindings<SessionRef>,
    pub(super) registrar: ProviderSessionRegistration,
    pub(super) _registrar_slot: Arc<OnceLock<ProviderSessionRegistration>>,
    pub(super) client: AgentSessionClient<WirePayloads>,
    pub(super) agent: ScriptedAgent,
    pub(super) run: TransportRun,
    pub(super) turn: TurnId,
    /// The session-log writer's task while the test holds every save (`start_with_held_log`).
    held_session_log: Option<switchboard_session_events::SessionLogWriterTask>,
}

impl JoinedApprovalStack {
    pub(super) async fn start() -> Self {
        Self::start_with_log(false).await
    }

    /// The same stack, but the real session-log writer saves nothing until
    /// [`Self::release_session_log`]: every force waits, queued, as a slow disk would hold it.
    pub(super) async fn start_with_held_log() -> Self {
        Self::start_with_log(true).await
    }

    /// Starts the held writer; the forces queued so far are saved in order.
    pub(super) fn release_session_log(&mut self) {
        if let Some(task) = self.held_session_log.take() {
            tokio::spawn(task.run(CancellationToken::new()));
        }
    }

    async fn start_with_log(hold_log: bool) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let runtime = central
            .host
            .central(&central.organization_id)
            .await
            .unwrap();
        for floor in [
            json!({"kind":"organization","organizationId":ORGANIZATION,"revision":3,"state":"active","permissionPolicyDigest":POLICY}),
            json!({"kind":"person","organizationId":ORGANIZATION,"personId":OWNER,"subjectId":OWNER_SUBJECT,"revision":4,"state":"active"}),
        ] {
            runtime
                .deliver_authorization_revision(&serde_json::from_value(floor).unwrap())
                .await
                .unwrap();
        }
        // The Owner approves only in a workspace they joined (`initiative/D123`).
        runtime
            .runtime()
            .statement_host()
            .run_batch(session_workspace_member_batch(OWNER))
            .await
            .unwrap();
        let signin = ApprovalSignIn::start(
            clock.clone(),
            central.origin(),
            FixturePerson {
                organization: ORGANIZATION,
                person: OWNER,
                subject: OWNER_SUBJECT,
                policy: POLICY,
                session: SESSION,
            },
            |now, _| {
                let mut person = Person::owner(ORGANIZATION, now).unwrap();
                person.second_factor_at = Some(now - 30);
                client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
            },
        )
        .await;

        let central_ref = &central;
        let enrolled = EnrolledFixtureMac::enroll(
            central.root_path(),
            "joined-approval-mac",
            clock.clone(),
            central.organization_id.as_str().parse().unwrap(),
            |machine| async move {
                let (enrollment, token) = central_ref
                    .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000da01")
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

        let registrar_slot = Arc::new(OnceLock::<ProviderSessionRegistration>::new());
        let session_record = ApprovalSessionRecord::new(Arc::downgrade(&registrar_slot));
        let (session_log, session_log_task) = switchboard_session_events::SessionLogWriter::open(
            &central.root_path().join("mac-session-log.sqlite"),
            clock.clone(),
            switchboard_session_events::RecordingBudget::default(),
        )
        .await
        .unwrap();
        session_log.run_startup_recovery().await.unwrap();
        let held_session_log = if hold_log {
            Some(session_log_task)
        } else {
            tokio::spawn(session_log_task.run(CancellationToken::new()));
            None
        };
        let core = compose_approval_core(
            clock.clone(),
            session_record,
            session_log,
            codex_router_host::ApprovalLogEffects::default(),
        );

        let dial = DialAddress::test_loopback(
            &central
                .url(central.organization_id.as_str())
                .replacen("http://", "ws://", 1),
        )
        .unwrap();
        let bridge_for_events = core.link_bridge.clone();
        let mac = enrolled
            .start_with_events(
                dial,
                clock.clone(),
                Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
                move |events| events.with_approval_link(bridge_for_events),
            )
            .await;

        // Wait until the DEL-13 approval link bridge reaches a live registered run.
        while core.link_bridge.current_router_run().is_none() {
            tokio::task::yield_now().await;
        }

        let session_database = enrolled.root().join("provider-operations.sqlite");
        let mut raw_store = ProviderOperationStore::open(&session_database)
            .await
            .unwrap();
        let calls_for_store = mac.system.central_calls();
        raw_store.restrict_registered_reads(move |_, attachment| {
            calls_for_store.registered_link().is_ok_and(|live_link| {
                attachment.enrollment_id.as_str() == live_link.enrollment().enrollment_id.as_str()
            })
        });
        let store = Arc::new(AsyncMutex::new(raw_store));
        let key_custody = KeychainDataKeyCustody::with_keychain(
            enrolled.root().join("secrets"),
            Arc::new(FixtureKeychain),
        );
        let workspace: WorkspaceId = SESSION_WORKSPACE.parse().unwrap();
        let credentials = Arc::new(AsyncMutex::new(
            switchboard_credentials_store::CredentialsStore::open_in_directory(enrolled.root())
                .await
                .unwrap(),
        ));
        let registrar = ProviderSessionRegistration::new(
            mac.system.central_calls(),
            key_custody.clone(),
            Arc::clone(&store),
            credentials,
            clock.clone(),
            None,
        );
        let _ = registrar_slot.set(registrar.clone());

        let (owner_bindings, endpoint_attachment) =
            Self::build_endpoint_bindings(&core, clock.clone());
        let (client, agent) = Self::connect_acp_client(clock.clone(), endpoint_attachment).await;

        let turn = deterministic_turn_id(1);
        let run = TransportRun {
            incarnation: OwnerIncarnation(uuid::Uuid::from_u128(11)),
            generation: SessionGeneration::from_number(1),
        };
        let wire = client.owner_wire();
        wire.open_route(run, AGENT_SESSION.to_owned());
        assert!(wire.activate_route(run));
        wire.apply_membership(
            run.incarnation,
            TurnMembership::ObservedEligible {
                run: run.generation,
                turn,
            },
        );

        Self {
            central,
            signin,
            enrolled,
            mac,
            clock,
            workspace,
            core,
            owner_bindings,
            registrar,
            _registrar_slot: registrar_slot,
            client,
            agent,
            run,
            turn,
            held_session_log,
        }
    }

    pub(super) fn build_endpoint_bindings(
        core: &ComposedApprovalCore,
        clock: Arc<dyn RuntimeClock>,
    ) -> (
        SessionOwnerApprovalBindings<SessionRef>,
        AcpApprovalCustodyAttachment,
    ) {
        let endpoint_attachment = core
            .acp_attachment
            .for_endpoint(Arc::new(RecordedUnansweredAsks::default()));
        let reg = endpoint_attachment.clone();
        let ret = endpoint_attachment.clone();
        let bindings = SessionOwnerApprovalBindings::new(
            Arc::clone(&core.session_binding_port),
            Arc::clone(&core.owner_values),
            clock,
            move |provider_session_id, local_binding| {
                reg.register_local_session_binding(provider_session_id, local_binding);
            },
            move |provider_session_id, local_binding| {
                ret.retire_local_session_binding(provider_session_id, local_binding);
            },
        );
        (bindings, endpoint_attachment)
    }

    pub(super) async fn connect_acp_client(
        clock: Arc<dyn RuntimeClock>,
        attachment: AcpApprovalCustodyAttachment,
    ) -> (AgentSessionClient<WirePayloads>, ScriptedAgent) {
        Self::connect_acp_client_with_behavior(clock, attachment, Arc::new(PlainBehavior)).await
    }

    pub(super) async fn connect_acp_client_with_behavior(
        clock: Arc<dyn RuntimeClock>,
        attachment: AcpApprovalCustodyAttachment,
        behavior: Arc<dyn acp_client_runtime::ProviderBehavior>,
    ) -> (AgentSessionClient<WirePayloads>, ScriptedAgent) {
        let (client_stream, agent_stream) = tokio::io::duplex(64 * 1024);
        let mut agent = ScriptedAgent::new(agent_stream);
        let init = AgentSessionClient::initialize_in_process(
            client_stream,
            tokio::spawn(std::future::pending()),
            Arc::new(RefusalPolicy) as Arc<dyn RequestPolicy<WirePayloads>>,
            Arc::new(NoopSink),
            behavior,
            clock,
        );
        let (client_res, ()) = tokio::join!(init, async {
            let init_req = agent.read().await;
            assert_eq!(init_req["method"], "initialize");
            agent
                .send(json!({
                    "jsonrpc": "2.0",
                    "id": init_req["id"],
                    "result": {
                        "protocolVersion": 1,
                        "agentCapabilities": {"loadSession": false},
                        "agentInfo": {"name": "del12-scripted", "version": "1.0.0"}
                    }
                }))
                .await;
        });
        let client = client_res.unwrap();
        client.attach_approval_custody(attachment);
        (client, agent)
    }

    pub(super) async fn wait_ready_router_run(bridge: &ApprovalLinkBridge) -> RouterRunId {
        loop {
            if let Some(run) = bridge.current_router_run() {
                return run;
            }
            tokio::task::yield_now().await;
        }
    }

    pub(super) fn session_ref(&self, agent_session_id: &str) -> SessionRef {
        self.session_ref_for_endpoint("claude-local", agent_session_id)
    }

    pub(super) fn session_ref_for_endpoint(
        &self,
        endpoint_id: &str,
        agent_session_id: &str,
    ) -> SessionRef {
        let machine_id = self.enrolled.address.machine_id.as_str();
        serde_json::from_value(json!({
            "endpoint": {"serviceId": machine_id, "endpointId": endpoint_id},
            "sessionId": agent_session_id
        }))
        .unwrap()
    }

    pub(super) async fn register_session_with_central(
        &self,
        agent_session_id: &str,
    ) -> CentralSessionId {
        let target = self.session_ref(agent_session_id);
        let central_id = self
            .register_target_with_central(target.clone(), agent_session_id)
            .await;
        self.owner_bindings
            .bind_session(&target, agent_session_id.to_owned());
        central_id
    }

    pub(super) async fn register_target_with_central(
        &self,
        target: SessionRef,
        _agent_session_id: &str,
    ) -> CentralSessionId {
        self.register_target_with_authority(
            target,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(self.workspace.clone()),
            },
            "019f0000-0000-7000-8000-00000000c101",
        )
        .await
    }

    pub(super) async fn register_child_session_with_central(
        &self,
        parent: SessionRef,
        child_session_id: &str,
        operation_id: &str,
    ) -> CentralSessionId {
        let target = self.session_ref(child_session_id);
        let central_id = self
            .register_target_with_authority(
                target.clone(),
                ProviderStartAuthority::Session {
                    creator: parent,
                    session_kind: collaboration_protocol::RequestedSessionKind::Delegate,
                    workspace: None,
                },
                operation_id,
            )
            .await;
        self.owner_bindings
            .bind_session(&target, child_session_id.to_owned());
        central_id
    }

    pub(super) async fn register_target_with_authority(
        &self,
        target: SessionRef,
        authority: ProviderStartAuthority,
        operation_id: &str,
    ) -> CentralSessionId {
        let actor: collaboration_protocol::ProviderIdentity =
            serde_json::from_value(json!({"humanId": "fixture-owner"})).unwrap();
        let create_request = ConversationCreateRequest {
            session_kind: None,
            operation_id: OperationId::try_from(operation_id.to_owned()).unwrap(),
            endpoint: target.endpoint.clone(),
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from("/fixture/del12".to_owned())
                .unwrap(),
            work_roots: Vec::new(),
            settings: Some(collaboration_protocol::ProviderRequestedSettings {
                mode: (String::from(target.endpoint.endpoint_id.clone()) != "codex-local")
                    .then(|| "plan".to_owned()),
                ..Default::default()
            }),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: actor.clone(),
            approver: actor.clone(),

            target_machine_id: None,
            full_access_approval_id: None,
        };
        let admitted = self
            .registrar
            .admit_fixture_start(create_request, authority)
            .map_err(|error| error.message())
            .expect("admit start");
        let (_req, prepared) = self
            .registrar
            .prepare_start(admitted)
            .await
            .map_err(|error| error.message())
            .expect("prepare start");
        let launch_reg =
            prepared.with_record(move |session_target, updated_at_ms| ProviderSessionRecord {
                account_profile_id: None,
                desired_state: Default::default(),
                antigravity_account_id: None,
                target: session_target,
                working_directory: "/fixture/del12".to_owned().try_into().unwrap(),
                created_by: actor.clone(),
                approver: actor,
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                updated_at_ms,
                resume: Default::default(),
            });
        let stopped = CancellationToken::new();
        launch_reg
            .register_opening(target.clone(), &stopped)
            .await
            .map_err(|error| error.message())
            .expect("register opening");
        // Production registration MUST populate the synchronous local approval record cache in-path!
        self.registrar
            .central_session_id(&target)
            .expect("production registration must populate local approval record cache")
    }

    /// Asserts that Central recorded `Delivery::ReceivedByHolder` for a delivered ending (Probe 6).
    pub(super) async fn wait_approval_received_by_holder(
        person: &mut PersonLinkClient,
        request_id: &ApprovalRequestId,
    ) -> Value {
        let mut last_wire = None;
        for _ in 0..256 {
            let reply = person.read_approval(request_id.clone()).await.unwrap();
            if let ApprovalReadReply::Request { view } = reply {
                let wire = serde_json::to_value(&view).unwrap();
                if wire["state"]["kind"] == "ended" {
                    let delivery = wire["state"]["delivery"]["kind"].as_str();
                    assert_ne!(
                        delivery,
                        Some("closedWithoutReceipt"),
                        "Central recorded closedWithoutReceipt instead of receivedByHolder: {wire}"
                    );
                    if delivery == Some("receivedByHolder") {
                        return wire;
                    }
                }
                last_wire = Some(wire);
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(
            last_wire
                .as_ref()
                .and_then(|wire| wire["state"]["delivery"]["kind"].as_str()),
            Some("receivedByHolder"),
            "Central did not record Delivery::ReceivedByHolder for {request_id}: {last_wire:?}"
        );
        last_wire.expect("approval view")
    }

    pub(super) async fn wait_pending_approvals(
        person: &mut PersonLinkClient,
        expected: usize,
    ) -> Vec<RequestSummary> {
        let mut found = None;
        for _ in 0..256 {
            let ApprovalListReply::Page { items, .. } = person
                .list_approvals(ApprovalListFilter::Waiting)
                .await
                .unwrap();
            if items.len() >= expected {
                found = Some(items.iter().map(RequestSummary::from).collect());
                break;
            }
            tokio::task::yield_now().await;
        }
        found.expect("Central did not observe expected waiting approvals")
    }

    pub(super) async fn wait_approval_ended_json(
        person: &mut PersonLinkClient,
        request_id: &ApprovalRequestId,
    ) -> Value {
        let mut found = None;
        for _ in 0..256 {
            let reply = person.read_approval(request_id.clone()).await.unwrap();
            if let ApprovalReadReply::Request { view } = reply {
                let wire = serde_json::to_value(&view).unwrap();
                if wire["state"]["kind"] == "ended" {
                    found = Some(wire);
                    break;
                }
            }
            tokio::task::yield_now().await;
        }
        found.expect("Central approval did not end")
    }

    pub(super) async fn close(self) {
        self.client.shutdown().await;
        self.signin.close().await;
        assert_eq!(self.mac.system.close().await, CloseReport::Closed);
        self.central.close().await.unwrap();
    }
}
