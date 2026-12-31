//! Recovery with reopened SQLite stores, an injected Keychain and the Central call lane.

use std::{
    future::poll_fn,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use central_link_client::{ClientAction, ConnectionAttempt, LinkClient};
use central_link_protocol::{CentralCall, CentralCallReply};
use codex_router_secret_store::{
    data_key_custody::{
        DataKeyCreation, DataKeyCustody, KeychainAccess, KeychainAccessError,
        KeychainDataKeyCustody,
    },
    session_secret_sealer::{
        SessionSecret as SecretText, SessionSecretContext, SessionSecretSealer,
    },
};
use collaboration_protocol::{
    ConversationCreateRequest, ProviderIdentity, ProviderRequestedPolicy,
    ProviderRequestedSettings, RouterAccess, SessionRef,
};
use fleet_identity_protocol::{
    EndFleetSessionReply, EndSessionTarget, EndedSessionCause, PresentedSessionSecret,
    RouterEndCause, SessionSecret, SessionSettlement,
};
use fleet_rpc::Envelope;
use router_clock::ManualClock;
use switchboard_central_link::central_call_lane::CentralCallHandle;
use switchboard_credentials_store::{
    CREDENTIALS_DATABASE, CredentialsStore, SessionCredentialWrite, StoredCredentialHarness,
};
use switchboard_message_system::{
    CentralWorkPort, EnrollmentPair, RegisteredWorkLink, WorkLinkEnrollment,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderSessionBinding, ProviderSessionRecord, ProviderSessionResumeInputs, StoredHarness,
    StoredSessionKind,
};
use tokio::sync::Mutex;

use super::ProviderSessionRegistration;

pub(super) const PARENT_ID: &str = "019f0000-0000-7000-8000-000000000001";
pub(super) const CHILD_ID: &str = "019f0000-0000-7000-8000-000000000002";
pub(super) const WORKSPACE_ID: &str = "019f0000-0000-7000-8000-000000000003";
pub(super) const OTHER_ID: &str = "019f0000-0000-7000-8000-000000000004";
const SERVICE_ID: &str = "019f0000-0000-7000-8000-000000000005";
const NOW: &str = "2030-03-17T17:46:40.000Z";

#[derive(Default)]
pub(super) struct LockableKey(pub(super) AtomicBool);

impl KeychainAccess for LockableKey {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        if self.0.load(Ordering::SeqCst) {
            return Err(KeychainAccessError::Unavailable);
        }
        Ok(Some(vec![0x71; 32]))
    }

    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}

pub(super) struct RegistrationFixture {
    root: tempfile::TempDir,
    pub(super) key: Arc<LockableKey>,
    custody: KeychainDataKeyCustody,
    pub(super) clock: Arc<ManualClock>,
    lane: CentralCallHandle,
    attempt: ConnectionAttempt,
    enrollment: WorkLinkEnrollment,
    port: CentralWorkPort,
    pub(super) attachment: ProviderRegistrationAttachment,
}

impl RegistrationFixture {
    pub(super) async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let key = Arc::new(LockableKey::default());
        let custody =
            KeychainDataKeyCustody::with_keychain(root.path().join("secrets"), key.clone());
        custody.load(DataKeyCreation::MayCreate).await.unwrap();
        let clock = Arc::new(ManualClock::new(NOW.parse().unwrap()));
        let enrollment = WorkLinkEnrollment {
            organization_id: "019f0000-0000-7000-8000-000000000006"
                .to_owned()
                .try_into()
                .unwrap(),
            machine_id: "019f0000-0000-7000-8000-000000000007".parse().unwrap(),
            enrollment_id: "019f0000-0000-7000-8000-000000000008"
                .to_owned()
                .try_into()
                .unwrap(),
        };
        let mut client = LinkClient::new(enrollment.machine_id.clone(), clock.clone());
        let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
            panic!("missing initial connection");
        };
        let lane = CentralCallHandle::default();
        lane.open_registered_for_test(clock.clone(), attempt.clone(), enrollment.clone());
        let port = CentralWorkPort::for_registered_test_lane(
            lane.clone(),
            EnrollmentPair::new(
                enrollment.organization_id.as_str().parse().unwrap(),
                "https://central.example/".parse().unwrap(),
            )
            .unwrap(),
            enrollment.machine_id.clone(),
        );
        let attachment = ProviderRegistrationAttachment {
            machine_id: enrollment.machine_id.clone(),
            organization_id: enrollment.organization_id.as_str().parse().unwrap(),
            enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
            workspace_id: WORKSPACE_ID.parse().unwrap(),
        };
        Self {
            root,
            key,
            custody,
            clock,
            lane,
            attempt,
            enrollment,
            port,
            attachment,
        }
    }

    pub(super) async fn with_heartbeats(
        enabled: bool,
    ) -> (
        Self,
        Option<switchboard_central_link::link_driver::simulated_link::SimulatedLink>,
    ) {
        let mut fixture = Self::new().await;
        if !enabled {
            return (fixture, None);
        }
        let enrollment = &fixture.enrollment;
        let link = switchboard_central_link::link_driver::simulated_link::SimulatedLink::start(
            fixture.clock.clone(),
            enrollment.clone(),
        )
        .await
        .unwrap();
        fixture.lane = link.calls();
        fixture.attempt = fixture
            .lane
            .registered_work_link()
            .unwrap()
            .connection()
            .clone();
        fixture.port = CentralWorkPort::for_registered_test_lane(
            fixture.lane.clone(),
            EnrollmentPair::new(
                enrollment.organization_id.as_str().parse().unwrap(),
                "https://central.example/".parse().unwrap(),
            )
            .unwrap(),
            enrollment.machine_id.clone(),
        );
        (fixture, Some(link))
    }

    pub(super) async fn open_registrar(&self) -> ProviderSessionRegistration {
        ProviderSessionRegistration::new(
            self.port.clone(),
            self.custody.clone(),
            Arc::new(Mutex::new(
                ProviderOperationStore::open(&self.root.path().join("provider-operations.sqlite"))
                    .await
                    .unwrap(),
            )),
            Arc::new(Mutex::new(
                CredentialsStore::open_in_directory_with_clock(
                    self.root.path(),
                    self.clock.as_ref(),
                )
                .await
                .unwrap(),
            )),
            self.clock.clone(),
            None,
        )
    }

    pub(super) fn link(&self) -> RegisteredWorkLink {
        self.port.registered_link().unwrap()
    }

    pub(super) fn connect(&mut self) {
        let mut client = LinkClient::new(self.enrollment.machine_id.clone(), self.clock.clone());
        let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
            panic!("missing replacement connection");
        };
        self.attempt = attempt;
        self.lane.open_registered_for_test(
            self.clock.clone(),
            self.attempt.clone(),
            self.enrollment.clone(),
        );
    }

    pub(super) fn disconnect(&self) {
        self.lane.retire_for_test(&self.attempt);
    }

    pub(super) fn request_retirement(&self, link: &RegisteredWorkLink) {
        self.port.request_retirement(link);
    }

    pub(super) fn end_enrollment(&self) {
        self.lane.end_enrollment_for_test();
    }

    pub(super) fn begin_enrollment(&self) {
        self.lane.new_binding_for_test();
    }

    pub(super) async fn provider_connection(&self) -> sqlx::SqliteConnection {
        self.open_sqlite("provider-operations.sqlite").await
    }

    pub(super) async fn credentials_connection(&self) -> sqlx::SqliteConnection {
        self.open_sqlite(CREDENTIALS_DATABASE).await
    }

    async fn open_sqlite(&self, filename: &str) -> sqlx::SqliteConnection {
        use sqlx::{Connection, sqlite::SqliteConnectOptions};
        sqlx::SqliteConnection::connect_with(
            &SqliteConnectOptions::new().filename(self.root.path().join(filename)),
        )
        .await
        .unwrap()
    }

    pub(super) async fn record_launch(
        &self,
        registrar: &ProviderSessionRegistration,
        target: &SessionRef,
        creator: ProviderRegistrationCreator,
        session_kind: StoredSessionKind,
    ) {
        let request = create_request();
        registrar
            .store
            .lock()
            .await
            .record_provider_launch(
                &ProviderSessionRecord {
                    target: target.clone(),
                    working_directory: request.working_directory,
                    requested_policy: request.requested_policy,
                    created_by: request.created_by,
                    approver: request.approver,
                    updated_at_ms: registrar.now_ms(),
                    resume: ProviderSessionResumeInputs::default(),
                    desired_state: Default::default(),
                    antigravity_account_id: None,
                },
                &self.attachment,
                &ProviderRegistrationLaunch {
                    central_grant_origin: false,
                    agent_program: StoredHarness::Claude,
                    creator,
                    session_kind,
                },
            )
            .await
            .unwrap();
    }

    pub(super) async fn record_registered_parent(&self, registrar: &ProviderSessionRegistration) {
        self.record_launch(
            registrar,
            &parent(),
            ProviderRegistrationCreator::RouterOperator,
            StoredSessionKind::Ordinary {},
        )
        .await;
        registrar
            .store
            .lock()
            .await
            .save_provider_registration(
                &parent(),
                &self.attachment,
                &ProviderSessionBinding::new(PARENT_ID.parse().unwrap()),
                registrar.now_ms(),
            )
            .await
            .unwrap();
    }

    pub(super) async fn save_parent_credential(
        &self,
        registrar: &ProviderSessionRegistration,
        enrollment: Option<&str>,
        endpoint: &str,
        corrupt: bool,
    ) {
        self.save_fixture_credential(
            registrar,
            ("lead", PARENT_ID),
            enrollment,
            endpoint,
            corrupt,
        )
        .await;
    }

    pub(super) async fn save_fixture_credential(
        &self,
        registrar: &ProviderSessionRegistration,
        (agent, central): (&str, &str),
        enrollment: Option<&str>,
        endpoint: &str,
        corrupt: bool,
    ) {
        let enrollment = enrollment.unwrap_or(self.attachment.enrollment_id.as_str());
        let mut sealed = SessionSecretSealer::load(&self.custody)
            .await
            .unwrap()
            .seal(
                &SessionSecretContext::new(
                    self.attachment.machine_id.as_str(),
                    enrollment,
                    agent,
                    central,
                )
                .unwrap(),
                &SecretText::copy_from(parent_secret().expose_secret()).unwrap(),
            )
            .unwrap();
        if corrupt {
            *sealed.last_mut().unwrap() ^= 1;
        }
        let write = SessionCredentialWrite::new(
            central.parse().unwrap(),
            self.attachment.machine_id.clone(),
            self.attachment.organization_id.as_str().to_owned(),
            enrollment.to_owned(),
            self.attachment.workspace_id.clone(),
            StoredCredentialHarness::Claude,
            SERVICE_ID.to_owned(),
            endpoint.to_owned(),
            agent.parse().unwrap(),
            sealed,
        )
        .unwrap();
        registrar
            .credentials
            .lock()
            .await
            .save_session_credential(&write, registrar.now_ms())
            .await
            .unwrap();
    }

    // The recovery worker runs on a separate task. Its lane does not wake the
    // fixture's driver until we deliver the answer, so keep pumping until it settles.
    pub(super) async fn wait_for_walk(&self, registrar: &ProviderSessionRegistration) {
        let settled = registrar.walk_finished.notified();
        tokio::pin!(settled);
        loop {
            tokio::select! {
                biased;
                () = &mut settled => return,
                () = tokio::task::yield_now() => {}
            }
        }
    }

    pub(super) async fn drive<T>(
        &self,
        action: impl Future<Output = T>,
        mut answer: impl FnMut(&CentralCall) -> CentralCallReply,
    ) -> T {
        tokio::pin!(action);
        poll_fn(|cx| {
            let result = action.as_mut().poll(cx);
            if result.is_pending() {
                let _answered = self.lane.take_and_answer_next_for_test(
                    &self.attempt,
                    self.clock.clone(),
                    &mut answer,
                );
            }
            result
        })
        .await
    }

    pub(super) fn expire_unanswered_call(&self) -> Option<CentralCall> {
        self.lane
            .leave_unanswered_for_test(&self.attempt, self.clock.clone(), || {
                self.clock.advance(super::CALL_BUDGET).unwrap();
            })
    }

    pub(super) fn settle_parent(&self, call: &CentralCall) -> CentralCallReply {
        let CentralCall::EndFleetSession(call) = call else {
            panic!("expected EndFleetSession")
        };
        assert!(
            matches!(&call.body.target, EndSessionTarget::CentralId { session_id, .. } if session_id.as_str() == PARENT_ID)
        );
        assert!(matches!(call.body.cause, RouterEndCause::GivenUp {}));
        CentralCallReply::EndFleetSession(Envelope {
            target: call.target.clone(),
            body: EndFleetSessionReply::Settled {
                central_session_id: PARENT_ID.parse().unwrap(),
                address: workspace_ids::SessionRef {
                    machine_id: self.attachment.machine_id.clone(),
                    session_id: "lead".parse().unwrap(),
                },
                settlement: SessionSettlement::Ended {
                    cause: EndedSessionCause::GivenUp {},
                    time: NOW.to_owned().try_into().unwrap(),
                },
            },
        })
    }
}

pub(super) fn session_ref(id: &str) -> SessionRef {
    SessionRef {
        endpoint: collaboration_protocol::EndpointRef {
            service_id: SERVICE_ID.to_owned().try_into().unwrap(),
            endpoint_id: "claude-local".to_owned().try_into().unwrap(),
        },
        session_id: id.to_owned().try_into().unwrap(),
    }
}

pub(super) fn parent() -> SessionRef {
    session_ref("lead")
}
pub(super) fn parent_secret() -> SessionSecret {
    SessionSecret::from_bytes(&[0x32; 32])
}
pub(super) fn parent_creator() -> ProviderRegistrationCreator {
    ProviderRegistrationCreator::Session {
        central_session_id: PARENT_ID.parse().unwrap(),
    }
}

pub(super) fn create_request() -> ConversationCreateRequest {
    let owner = ProviderIdentity::try_human("fixture-owner".to_owned()).unwrap();
    ConversationCreateRequest {
        session_kind: None,
        operation_id: OTHER_ID.to_owned().try_into().unwrap(),
        endpoint: parent().endpoint,
        working_directory: "/fixture/project".to_owned().try_into().unwrap(),
        created_by: owner.clone(),
        approver: owner,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("default".to_owned()),
            model: None,
            effort: None,
            fast: None,
        }),
        generation: None,
        work_roots: vec![],
        target_machine_id: None,
        full_access_approval_id: None,
    }
}

pub(super) fn assert_parent_secret(presented: &PresentedSessionSecret) {
    let PresentedSessionSecret::Secret { secret } = presented else {
        panic!("expected the creator's secret")
    };
    assert!(secret == &parent_secret(), "incorrect creator secret");
}

pub(super) fn no_central_call(call: &CentralCall) -> CentralCallReply {
    assert!(
        !matches!(call, CentralCall::EndFleetSession(_)),
        "transient failure sent EndFleetSession"
    );
    panic!("unexpected Central RPC during local binding validation");
}
