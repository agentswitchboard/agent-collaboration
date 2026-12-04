//! Real local Central (`TokioWorkspaceHost`) + real DEL-13 WS link + real `ProviderSessionRegistration`
//! + real `ApprovalCustodyService` + real `AgentSessionClient` fixture for DEL-12 Issue 5 proofs.

#![expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "integration test fixtures fail directly on unexpected wire or Central state"
)]

use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

#[path = "agent_fixture.rs"]
mod agent_fixture;
pub(super) use agent_fixture::{
    NoopSink, PlainBehavior, RefusalPolicy, ScriptedAgent, WirePayloads,
};

use acp_client_runtime::{AgentSessionClient, approval_bridge::AcpApprovalCustodyAttachment};
use approval_request_protocol::{
    ApprovalListFilter, ApprovalListReply, ApprovalReadReply, RequestSummary,
};
use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use central_person_link_client::{
    PersonLinkClient,
    test_support::{fixture_authority::FixturePerson, fixture_signin::ApprovalSignIn},
};
use codex_router_host::{ComposedApprovalCore, compose_approval_core};
use codex_router_secret_store::{
    data_key_custody::{KeychainAccess, KeychainAccessError, KeychainDataKeyCustody},
    session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
};
use collaboration_central_conformance::{
    session_link_scenarios::SESSION_WORKSPACE,
    signin_fixtures::{
        ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person, SESSION,
        person_link::{LinkRoute, client_link_bearer},
    },
};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_protocol::{ProviderRequestedPolicy, RouterAccess, SessionRef};
use fleet_identity_protocol::{
    HarnessKind, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode, SessionCreator,
    SessionKind,
};
use provider_session_machines::{
    SessionGeneration, session_owner::OwnerIncarnation, session_turn_machine::TurnId,
};
use router_clock::{ManualClock, RuntimeClock};
use serde_json::{Value, json};
use switchboard_approval_custody::SessionOwnerApprovalBindings;
use switchboard_central_link::DialAddress;
use switchboard_harness_contracts::{RequestPolicy, TransportRun, TurnMembership};
use switchboard_message_system::{
    ApprovalLinkBridge, CentralWorkOutcome, CloseReport,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient, RunningFixtureMac},
};
use switchboard_session_registration::{
    ApprovalSessionRecord, InvalidDefaultSessionWorkspace, ProviderSessionRegistration,
};
use switchboard_session_store::{
    ProviderOperationStore, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderSessionBinding, ProviderSessionRecord, StoredHarness,
    StoredSessionKind,
};
use tokio::sync::Mutex as AsyncMutex;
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
    pub(super) store: Arc<AsyncMutex<ProviderOperationStore>>,
    pub(super) key_custody: KeychainDataKeyCustody,
    pub(super) client: AgentSessionClient<WirePayloads>,
    pub(super) agent: ScriptedAgent,
    pub(super) run: TransportRun,
    pub(super) turn: TurnId,
}

impl JoinedApprovalStack {
    pub(super) async fn start() -> Self {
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
        let core = compose_approval_core(clock.clone(), session_record);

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
        let store = Arc::new(AsyncMutex::new(
            ProviderOperationStore::open(&session_database)
                .await
                .unwrap(),
        ));
        let key_custody = KeychainDataKeyCustody::with_keychain(
            enrolled.root().join("secrets"),
            Arc::new(FixtureKeychain),
        );
        let workspace: WorkspaceId = SESSION_WORKSPACE.parse().unwrap();
        let registrar = ProviderSessionRegistration::new(
            mac.system.central_calls(),
            key_custody.clone(),
            Arc::clone(&store),
            clock.clone(),
            Err(InvalidDefaultSessionWorkspace),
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
            store,
            key_custody,
            client,
            agent,
            run,
            turn,
        }
    }

    pub(super) fn build_endpoint_bindings(
        core: &ComposedApprovalCore,
        clock: Arc<dyn RuntimeClock>,
    ) -> (
        SessionOwnerApprovalBindings<SessionRef>,
        AcpApprovalCustodyAttachment,
    ) {
        let endpoint_attachment = core.acp_attachment.for_endpoint();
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
        let (client_stream, agent_stream) = tokio::io::duplex(64 * 1024);
        let mut agent = ScriptedAgent::new(agent_stream);
        let init = AgentSessionClient::initialize_in_process(
            client_stream,
            tokio::spawn(std::future::pending()),
            Arc::new(RefusalPolicy) as Arc<dyn RequestPolicy<WirePayloads>>,
            Arc::new(NoopSink),
            Arc::new(PlainBehavior),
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
        agent_session_id: &str,
    ) -> CentralSessionId {
        let link = self.mac.system.central_calls().registered_link().unwrap();
        let enrollment = link.enrollment();
        let record = ProviderSessionRecord {
            target: target.clone(),
            working_directory: "/fixture/del12".to_owned().try_into().unwrap(),
            created_by: serde_json::from_value(json!({"humanId": "fixture-owner"})).unwrap(),
            approver: serde_json::from_value(json!({"humanId": "fixture-owner"})).unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            updated_at_ms: self.clock.utc_now().timestamp_millis(),
            resume: Default::default(),
        };
        let attachment = ProviderRegistrationAttachment {
            machine_id: enrollment.machine_id.clone(),
            enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
            organization_id: enrollment.organization_id.as_str().parse().unwrap(),
            workspace_id: self.workspace.clone(),
        };
        let is_cursor = String::from(target.endpoint.endpoint_id.clone()).contains("cursor");
        let (stored_harness, wire_harness) = if is_cursor {
            (StoredHarness::Cursor, HarnessKind::Cursor)
        } else {
            (StoredHarness::Claude, HarnessKind::Claude)
        };
        let launch = ProviderRegistrationLaunch {
            agent_program: stored_harness,
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        };
        self.store
            .lock()
            .await
            .record_provider_launch(&record, &attachment, &launch)
            .await
            .unwrap();
        let deadline = self.clock.monotonic_now().after(Duration::from_secs(10));
        let answer = self
            .mac
            .system
            .central_calls()
            .call_on::<RegisterFleetSessionRpc>(
                &link,
                enrollment.organization_id.clone(),
                RegisterFleetSession {
                    agent_session_id: agent_session_id.parse().unwrap(),
                    workspace_id: Some(self.workspace.clone()),
                    agent_program: wire_harness,
                    session_kind: SessionKind::Ordinary {},
                    creator: SessionCreator::RouterOperator {},
                    mode: RegisterMode::Initial {},
                },
                deadline,
            )
            .await;
        let (central_session_id, secret) =
            if let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
                central_session_id,
                secret,
                ..
            }) = answer
            {
                Some((central_session_id, secret))
            } else {
                None
            }
            .expect("session registration must succeed");
        let sealer = SessionSecretSealer::load(&self.key_custody).await.unwrap();
        let ctx = SessionSecretContext::new(
            attachment.machine_id.as_str(),
            attachment.enrollment_id.as_str(),
            agent_session_id,
            central_session_id.as_str(),
        )
        .unwrap();
        let sealed = sealer
            .seal(
                &ctx,
                &SessionSecret::copy_from(secret.expose_secret()).unwrap(),
            )
            .unwrap();
        let binding = ProviderSessionBinding::new(central_session_id.clone(), sealed).unwrap();
        self.store
            .lock()
            .await
            .save_provider_registration(
                &target,
                &attachment,
                &binding,
                self.clock.utc_now().timestamp_millis(),
            )
            .await
            .unwrap();
        assert!(
            self.registrar
                .refresh_local_approval_records()
                .await
                .is_ok(),
            "local approval record cache refresh must succeed"
        );
        central_session_id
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
                found = Some(items);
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
