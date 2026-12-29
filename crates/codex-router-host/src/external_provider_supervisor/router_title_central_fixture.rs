//! A real Tokio Central, an enrolled Mac on its work link, and provider sessions registered
//! with that Central in the Mac's operation store, for the Router-title settlement tests
//! (`session-stream/DEL-15`, R75). The link can be taken down and served again; the one
//! `ManualClock` is the only time, and every wait is bounded by attempts.

use std::{path::Path, sync::Arc, time::Duration};

use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use central_storage::{SqlValue, Statement};
use codex_router_secret_store::data_key_custody::{
    KeychainAccess, KeychainAccessError, KeychainDataKeyCustody,
};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_protocol::{
    EndpointId, EndpointRef, ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef,
    UuidIdentity,
};
use fleet_identity_protocol::{
    HarnessKind, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode, SessionCreator,
    SessionKind,
};
use router_clock::{ManualClock, RuntimeClock};
use switchboard_message_system::{
    CentralWorkOutcome, CloseReport, MessageSystemStatus,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient, RunningFixtureMac},
};
use switchboard_session_events::{ProviderSessionEventHub, SessionLogWriter};
use switchboard_session_registration::{ProviderSessionRegistration, SessionTitleProducer};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderSessionBinding, ProviderSessionRecord, StoredHarness, StoredSessionKind,
};
use tokio::sync::Mutex;
use workspace_ids::CentralSessionId;

use crate::ExternalProviderSupervisor;

/// One-second clock steps before a resumed link must be registered again.
const RELINK_CLOCK_STEPS: usize = 60;
/// Scheduler turns without a Mac status change before the clock steps.
const TURNS_PER_QUIET_STEP: usize = 4_096;
/// Scheduler turns before a lane with nothing left to send must have left.
const LANE_EXIT_ATTEMPTS: usize = 100_000;
/// Status changes and clock steps, together, before a resumed link must be registered.
const RELINK_EVENTS: usize = 1_000;

/// The Central and enrolled Mac every Router-title test runs against.
pub(super) struct TitleCentral {
    pub(super) central: MachineLinkFixture,
    pub(super) mac: RunningFixtureMac,
    enrolled: EnrolledFixtureMac,
    pub(super) clock: Arc<ManualClock>,
}

/// Titles never load the data key; a Keychain read would fail the test.
struct NoKeychain;

impl KeychainAccess for NoKeychain {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }

    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}

impl TitleCentral {
    /// Central with the session workspace allowed to a Mac enrolled as `name`, whose work link
    /// is up.
    pub(super) async fn start(name: &str, grant_request: &str) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let central_ref = &central;
        let enrolled = EnrolledFixtureMac::enroll(
            central.root_path(),
            name,
            clock.clone(),
            central.organization_id.as_str().parse().unwrap(),
            |machine| async move {
                let (enrollment, token) = central_ref
                    .grant_machine(machine.as_str(), grant_request)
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
        let address = switchboard_central_link::DialAddress::test_loopback(
            &central
                .url(central.organization_id.as_str())
                .replacen("http://", "ws://", 1),
        )
        .unwrap();
        let mac = enrolled
            .start(
                address,
                clock.clone(),
                Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
                None,
            )
            .await;
        Self {
            central,
            mac,
            enrolled,
            clock,
        }
    }

    pub(super) fn root(&self) -> &Path {
        self.enrolled.root()
    }

    pub(super) async fn open_store(&self) -> Arc<Mutex<ProviderOperationStore>> {
        Arc::new(Mutex::new(
            ProviderOperationStore::open(&self.root().join("provider.sqlite"))
                .await
                .unwrap(),
        ))
    }

    /// A supervisor over `store` composed as the Host composes it once Central registration
    /// starts: the registrar on this Mac's work link and the title producer over it. It
    /// drives no agent.
    pub(super) async fn supervisor(
        &self,
        store: Arc<Mutex<ProviderOperationStore>>,
    ) -> Arc<ExternalProviderSupervisor> {
        let hub = ProviderSessionEventHub::new(
            self.clock.clone(),
            crate::provider_test_support::registration_scope(Arc::clone(&store)),
        );
        let (supervisor, registrar) = self.unstarted_supervisor(store, hub).await;
        supervisor.start_session_title_producer(&registrar);
        supervisor
    }

    /// As [`Self::supervisor`], over the Router's session log, where renames are kept.
    pub(super) async fn supervisor_with_session_log(
        &self,
        store: Arc<Mutex<ProviderOperationStore>>,
        log: Arc<SessionLogWriter>,
    ) -> Arc<ExternalProviderSupervisor> {
        let hub = ProviderSessionEventHub::new(
            self.clock.clone(),
            crate::provider_test_support::registration_scope(Arc::clone(&store)),
        )
        .with_session_log(log);
        let (supervisor, registrar) = self.unstarted_supervisor(store, hub).await;
        supervisor.start_session_title_producer(&registrar);
        supervisor
    }

    /// A supervisor over `store` and `hub` whose title producer has not started, with the
    /// registrar to start one over.
    pub(super) async fn unstarted_supervisor(
        &self,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: ProviderSessionEventHub,
    ) -> (Arc<ExternalProviderSupervisor>, ProviderSessionRegistration) {
        let supervisor = Arc::new(
            ExternalProviderSupervisor::new_with_hub(
                Vec::new(),
                Arc::clone(&store),
                Some(Arc::new(hub)),
                None,
                self.clock.clone(),
            )
            .unwrap(),
        );
        let credentials = Arc::new(Mutex::new(
            switchboard_credentials_store::CredentialsStore::open_in_directory(self.root())
                .await
                .unwrap(),
        ));
        supervisor.require_central_start_authority(
            store,
            self.mac.system.central_calls(),
            KeychainDataKeyCustody::with_keychain(
                self.root().join("secrets"),
                Arc::new(NoKeychain),
            ),
            credentials,
            self.root(),
        );
        let registrar = supervisor
            .services
            .central_start_admission
            .get()
            .cloned()
            .unwrap();
        (supervisor, registrar)
    }

    /// Records `agent_session` as launched on this Mac; its registration is not saved.
    pub(super) async fn launch(
        &self,
        store: &Mutex<ProviderOperationStore>,
        agent_session: &str,
    ) -> (SessionRef, ProviderRegistrationAttachment) {
        let link = self.mac.system.central_calls().registered_link().unwrap();
        let enrollment = link.enrollment();
        let target = SessionRef {
            endpoint: EndpointRef {
                service_id: UuidIdentity::try_from(enrollment.machine_id.as_str().to_owned())
                    .unwrap(),
                endpoint_id: EndpointId::try_from("claude-local".to_owned()).unwrap(),
            },
            session_id: agent_session.to_owned().try_into().unwrap(),
        };
        let owner = ProviderIdentity::try_human("title-fixture-owner".to_owned()).unwrap();
        let record = ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: "/fixture/title-project".to_owned().try_into().unwrap(),
            created_by: owner.clone(),
            approver: owner,
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            updated_at_ms: self.now_ms(),
            resume: Default::default(),
        };
        let attachment = ProviderRegistrationAttachment {
            machine_id: enrollment.machine_id.clone(),
            enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
            organization_id: enrollment.organization_id.as_str().parse().unwrap(),
            workspace_id: SESSION_WORKSPACE.parse().unwrap(),
        };
        let launch = ProviderRegistrationLaunch {
            central_grant_origin: false,
            agent_program: StoredHarness::Claude,
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        };
        store
            .lock()
            .await
            .record_provider_launch(&record, &attachment, &launch)
            .await
            .unwrap();
        (target, attachment)
    }

    /// Registers `agent_session` with Central and saves the registration on this Mac.
    pub(super) async fn register_session(
        &self,
        store: &Mutex<ProviderOperationStore>,
        agent_session: &str,
    ) -> (SessionRef, CentralSessionId) {
        let (target, attachment) = self.launch(store, agent_session).await;
        let calls = self.mac.system.central_calls();
        let link = calls.registered_link().unwrap();
        let answer = calls
            .call_on::<RegisterFleetSessionRpc>(
                &link,
                link.enrollment().organization_id.clone(),
                RegisterFleetSession {
                    agent_session_id: agent_session.parse().unwrap(),
                    workspace_id: Some(attachment.workspace_id.clone()),
                    agent_program: HarnessKind::Claude,
                    session_kind: SessionKind::Ordinary {},
                    creator: SessionCreator::RouterOperator {},
                    mode: RegisterMode::Initial {},
                    title: None,
                    working_folder: None,
                    summary: None,
                },
                self.clock.monotonic_now().after(Duration::from_secs(5)),
            )
            .await;
        let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
            central_session_id,
            ..
        }) = answer
        else {
            panic!("Central must register the session");
        };
        self.save_registration(store, &target, &attachment, &central_session_id)
            .await;
        (target, central_session_id)
    }

    /// Saves `agent_session` on this Mac as registered under a Central id Central never made.
    pub(super) async fn register_unknown_to_central(
        &self,
        store: &Mutex<ProviderOperationStore>,
        agent_session: &str,
    ) -> SessionRef {
        let (target, attachment) = self.launch(store, agent_session).await;
        let made_up: CentralSessionId = "019f0000-0000-7000-8000-00000000d151".parse().unwrap();
        self.save_registration(store, &target, &attachment, &made_up)
            .await;
        target
    }

    async fn save_registration(
        &self,
        store: &Mutex<ProviderOperationStore>,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        central_session_id: &CentralSessionId,
    ) {
        store
            .lock()
            .await
            .save_provider_registration(
                target,
                attachment,
                &ProviderSessionBinding::new(central_session_id.clone()),
                self.now_ms(),
            )
            .await
            .unwrap();
    }

    /// Central's stored title and title number for `session`.
    pub(super) async fn stored_title(&self, session: &CentralSessionId) -> Vec<Vec<SqlValue>> {
        self.central
            .host
            .central(&self.central.organization_id)
            .await
            .unwrap()
            .runtime()
            .statement_host()
            .read(Statement {
                sql: "SELECT title, title_seq FROM actor_machine_sessions WHERE central_session_id=?",
                args: vec![SqlValue::Text(session.as_str().to_owned())],
            })
            .await
            .unwrap()
            .rows
    }

    /// Central stops serving the work link, and the Mac sees it go.
    pub(super) async fn take_link_down(&mut self) {
        self.central.interrupt_link().await.unwrap();
        let mut status = self.mac.system.status();
        status
            .wait_for(|sample| sample.status == MessageSystemStatus::Connecting)
            .await
            .unwrap();
        assert!(self.mac.system.central_calls().registered_link().is_err());
    }

    /// Central serves the work link again; waits until the Mac has registered a link on it.
    /// The Mac redials on the one clock, so the clock steps one second whenever the Mac's
    /// status has not moved for a bounded number of scheduler turns; a dial in progress is
    /// never hurried.
    pub(super) async fn bring_link_up(&mut self) {
        self.central.resume_link().await.unwrap();
        let calls = self.mac.system.central_calls();
        let mut status = self.mac.system.status();
        let mut clock_steps = 0;
        for _ in 0..RELINK_EVENTS {
            if calls.registered_link().is_ok() {
                return;
            }
            let moved = tokio::select! {
                biased;
                changed = status.changed() => changed.is_ok(),
                () = scheduler_turns(TURNS_PER_QUIET_STEP) => false,
            };
            if !moved {
                assert!(
                    clock_steps < RELINK_CLOCK_STEPS,
                    "the Mac registered no work link within {RELINK_CLOCK_STEPS} clock steps"
                );
                clock_steps += 1;
                self.clock.advance(Duration::from_secs(1)).unwrap();
            }
        }
        panic!("the Mac registered no work link within {RELINK_EVENTS} status changes or steps");
    }

    pub(super) async fn close(self) {
        assert_eq!(self.mac.system.close().await, CloseReport::Closed);
        self.central.close().await.unwrap();
    }

    fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }
}

pub(super) async fn scheduler_turns(turns: usize) {
    for _ in 0..turns {
        tokio::task::yield_now().await;
    }
}

/// The title producer the supervisor composed.
pub(super) fn title_producer(supervisor: &ExternalProviderSupervisor) -> &SessionTitleProducer {
    supervisor.services.title_producer.get().unwrap()
}

/// Waits, bounded by scheduler turns, until `target` has no title lane.
pub(super) async fn until_no_title_lane(producer: &SessionTitleProducer, target: &SessionRef) {
    for _ in 0..LANE_EXIT_ATTEMPTS {
        if !producer.has_title_lane(target) {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the title lane did not leave within {LANE_EXIT_ATTEMPTS} scheduler turns");
}

/// What Central stores for a session whose title is `title` at number `title_seq`.
pub(super) fn stored(title: &str, title_seq: i64) -> Vec<Vec<SqlValue>> {
    vec![vec![
        SqlValue::Text(title.to_owned()),
        SqlValue::Integer(title_seq.try_into().unwrap()),
    ]]
}

/// What Central stores for a session whose registration gave no title.
pub(super) fn untitled() -> Vec<Vec<SqlValue>> {
    vec![vec![
        SqlValue::Null,
        SqlValue::Integer(0_i64.try_into().unwrap()),
    ]]
}
