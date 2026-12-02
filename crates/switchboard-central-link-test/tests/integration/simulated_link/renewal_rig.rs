//! One Mac renewing its enrollment with the real sign-in client, refresh
//! owner, lease source and SQLite enrollment store, and dialing the real
//! Central over Turmoil TCP. All waits are on one injected `ManualClock`.
#![expect(
    clippy::panic,
    reason = "The rig reports the unexpected link or store state it observed."
)]

use std::{
    collections::BTreeSet,
    os::unix::fs::DirBuilderExt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use central_link_client::EnrollmentEnd;
use collaboration_central_conformance::signin_fixtures as signed;
use collaboration_central_tokio::test_support::MachineLinkFixture;
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use serde_json::json;
use switchboard_central_link::{
    DialAddress,
    lease_source::{ApprovalServiceTarget, LeaseFailure, LeaseFuture, LeaseSource},
    link_driver::{DriverSettings, LinkDriver},
    link_lane::{LinkLaneHandle, link_lane_channel},
    link_policy::{LeaseVersion, LinkStatus},
};
use switchboard_link_lease::EnrollmentLeaseSource;
use switchboard_machine_core_store::{MACHINE_LOCAL_DATABASE, load_or_create_machine_id};
use switchboard_machine_enrollment::{
    BindingGeneration, ConditionalWrite, CredentialStore, EnrollmentBinding, EnrollmentContext,
    EnrollmentEnd as StoredEnding, EnrollmentKey, RefreshCredential, SecretValue, SignInClient,
    StoredEnrollment,
};
use switchboard_machine_enrollment_store::{
    MachineEnrollmentStore,
    test_support::{KeychainAccess, KeychainAccessError, KeychainDataKeyCustody},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};
use turmoil::net::TcpStream;
use workspace_ids::MachineId;

use super::{
    CENTRAL, LINK_PORT,
    renewal_origin_store::LoopbackOriginStore,
    renewal_sign_in::{INITIAL_REFRESH, MacEnrollment, ScriptedSignIn, SignInConfig},
    simulation_clock::ObservedClock,
};

/// The real client's wait for one sign-in answer (`sign_in_client.rs`). The
/// rig checks the client armed exactly this wait on each stalled request.
pub(super) const SIGN_IN_WAIT: Duration = Duration::from_secs(30);
/// The lease source's retry when sign-in names no `Retry-After`.
pub(super) const UNNAMED_RETRY: Duration = Duration::from_secs(30);

/// Central approves this Mac's own machine id, as an owner's device-login
/// approval would, and returns the enrollment it created.
async fn approve_machine(central: &MachineLinkFixture, machine_id: &MachineId) -> String {
    let now = central.clock.utc_now().timestamp();
    let runtime = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let approval = runtime
        .decide_device_login(
            &serde_json::from_value(json!({
                "organizationId": central.organization_id.as_str(),
                "approver": signed::OWNER,
                "permissionChecked": "machine:enroll",
                "requestId": "019f0000-0000-7000-8000-00000000cf21",
                "machineId": machine_id.as_str(),
                "label": "Renewal simulation Mac",
                "allowedWorkspaces": [],
                "approverSecondFactorAt": now - 60,
                "codeExpiresAt": now + 600,
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let approval = serde_json::to_value(approval).unwrap();
    assert_eq!(approval.get("result"), Some(&json!("approved")));
    approval
        .get("enrollmentId")
        .and_then(serde_json::Value::as_str)
        .unwrap()
        .to_owned()
}

struct FixtureKeychain;

impl KeychainAccess for FixtureKeychain {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        Ok(Some(vec![0x52; 32]))
    }

    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}

/// Counts the driver's lease requests on their way to the real lease source.
struct CountedLeases {
    source: Arc<EnrollmentLeaseSource>,
    acquisitions: Arc<AtomicUsize>,
}

impl LeaseSource<EnrollmentKey> for CountedLeases {
    fn registration_target(
        &self,
        key: &EnrollmentKey,
    ) -> Result<ApprovalServiceTarget, LeaseFailure> {
        self.source.registration_target(key)
    }

    fn acquire<'lease>(
        &'lease self,
        key: &'lease EnrollmentKey,
        newer_than: Option<LeaseVersion>,
    ) -> LeaseFuture<'lease, EnrollmentKey> {
        self.acquisitions.fetch_add(1, Ordering::SeqCst);
        self.source.acquire(key, newer_than)
    }

    fn end(&self, key: &EnrollmentKey, cause: EnrollmentEnd) {
        self.source.end(key, cause);
    }
}

pub(super) struct RenewalRig {
    pub(super) clock: Arc<ManualClock>,
    pub(super) sign_in: ScriptedSignIn,
    driver_clock: Arc<ObservedClock>,
    store: LoopbackOriginStore,
    lease: Arc<EnrollmentLeaseSource>,
    key: EnrollmentKey,
    status: watch::Receiver<LinkStatus>,
    seen_statuses: Arc<Mutex<Vec<LinkStatus>>>,
    acquisitions: Arc<AtomicUsize>,
    dials: Arc<AtomicUsize>,
    barrier: mpsc::UnboundedSender<oneshot::Sender<()>>,
    _lane: LinkLaneHandle,
    _settings: watch::Sender<DriverSettings<EnrollmentKey>>,
    shutdown: watch::Sender<bool>,
    driver: JoinHandle<()>,
    recorder: JoinHandle<()>,
}

impl RenewalRig {
    pub(super) async fn start(
        clock: Arc<ManualClock>,
        central: Arc<MachineLinkFixture>,
        config: SignInConfig,
    ) -> Self {
        let directory = central.root_path().join("renewal-mac");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let machine_id = load_or_create_machine_id(&directory, clock.utc_now().timestamp_millis())
            .await
            .unwrap();
        let enrollment = approve_machine(&central, &machine_id).await;
        let mac = MacEnrollment {
            machine: machine_id.as_str().to_owned(),
            enrollment: enrollment.clone(),
        };
        let sign_in = ScriptedSignIn::start(clock.clone(), &central, mac, config).await;
        let client =
            SignInClient::new_loopback_for_test(sign_in.issuer.clone(), clock.clone(), |_| {})
                .unwrap();
        let store = LoopbackOriginStore::new(
            MachineEnrollmentStore::open(
                &directory.join(MACHINE_LOCAL_DATABASE),
                KeychainDataKeyCustody::with_keychain(
                    directory.join("secrets"),
                    Arc::new(FixtureKeychain),
                ),
                machine_id.clone(),
                clock.clone(),
            )
            .await
            .unwrap(),
            client.deployment().clone(),
        );
        let organization_id = central.organization_id.as_str().parse().unwrap();
        let binding = EnrollmentBinding {
            context: EnrollmentContext {
                machine_id: machine_id.clone(),
                organization_id,
                deployment: client.deployment().clone(),
            },
            generation: BindingGeneration::from_persisted(1).unwrap(),
            credential: RefreshCredential {
                enrollment_id: enrollment.parse().unwrap(),
                refresh_token: SecretValue::new(INITIAL_REFRESH.to_owned()).unwrap(),
            },
        };
        assert_eq!(
            store
                .replace(BindingGeneration::EMPTY, &binding)
                .await
                .unwrap(),
            ConditionalWrite::Applied
        );
        let key = binding.key();
        let owner = client.refresh_owner(
            store.clone(),
            machine_id.clone(),
            central.organization_id.as_str().parse().unwrap(),
        );
        let lease = Arc::new(EnrollmentLeaseSource::start(
            owner,
            clock.clone(),
            Arc::new(BTreeSet::new()),
        ));
        let address = format!(
            "ws://127.0.0.1:{LINK_PORT}/v1/organizations/{}/link",
            central.organization_id.as_str(),
        );
        let (settings, settings_rx) = watch::channel(DriverSettings {
            binding: Some(key.clone()),
            address: DialAddress::test_loopback(&address),
        });
        let (shutdown, shutdown_rx) = watch::channel(false);
        let (status_tx, status) = watch::channel(LinkStatus::NotEnrolled);
        let (lane, owner_lane) = link_lane_channel();
        let acquisitions = Arc::new(AtomicUsize::new(0));
        let dials = Arc::new(AtomicUsize::new(0));
        let driver_clock = Arc::new(ObservedClock::new(clock.clone()));
        let link = LinkDriver {
            machine_id,
            clock: driver_clock.clone(),
            lease_source: Arc::new(CountedLeases {
                source: lease.clone(),
                acquisitions: acquisitions.clone(),
            }),
            settings: settings_rx,
            shutdown: shutdown_rx,
            status: status_tx,
            lane: owner_lane,
        };
        let (barrier, mut barrier_requests) = mpsc::unbounded_channel::<oneshot::Sender<()>>();
        let counted_dials = dials.clone();
        let driver = tokio::spawn(async move {
            let run = link.run_with_test_transport(move || {
                counted_dials.fetch_add(1, Ordering::SeqCst);
                async move { TcpStream::connect((CENTRAL, LINK_PORT)).await }
            });
            tokio::pin!(run);
            loop {
                tokio::select! {
                    biased;
                    () = &mut run => break,
                    request = barrier_requests.recv() => {
                        let Some(ack) = request else { break };
                        // The driver's own future was polled before this acknowledgement.
                        let _ = ack.send(());
                    }
                }
            }
        });
        let seen_statuses = Arc::new(Mutex::new(Vec::new()));
        let recorder = tokio::spawn({
            let mut watched = status.clone();
            let seen = seen_statuses.clone();
            async move {
                while watched.changed().await.is_ok() {
                    let current = watched.borrow_and_update().clone();
                    seen.lock().unwrap().push(current);
                }
            }
        });
        Self {
            clock,
            sign_in,
            driver_clock,
            store,
            lease,
            key,
            status,
            seen_statuses,
            acquisitions,
            dials,
            barrier,
            _lane: lane,
            _settings: settings,
            shutdown,
            driver,
            recorder,
        }
    }

    pub(super) fn now(&self) -> ClockInstant {
        self.clock.monotonic_now()
    }

    pub(super) fn advance_to(&self, at: ClockInstant) {
        let now = self.now();
        assert!(at >= now, "the injected clock only moves forward");
        self.clock
            .advance(at.saturating_duration_since(now))
            .unwrap();
    }

    /// The real sign-in client armed its 30-second wait for this request.
    pub(super) fn assert_sign_in_wait_armed(&self, dispatched_at: ClockInstant) {
        let deadline = dispatched_at.after(SIGN_IN_WAIT);
        assert!(
            self.clock
                .wait_registrations_since(0)
                .iter()
                .any(|wait| wait.deadline == deadline
                    && wait.first_polled_at.is_some()
                    && !wait.dropped),
            "the sign-in request has no armed {SIGN_IN_WAIT:?} wait"
        );
    }

    /// The instant the driver will next ask for a lease. A transient answer
    /// must leave a retry armed, never a fault or an ended enrollment.
    pub(super) async fn next_lease_retry(&self) -> ClockInstant {
        let mut status = self.status.clone();
        tokio::select! {
            deadline = self.driver_clock.next_active_deadline() => deadline,
            settled = status.wait_for(|status| matches!(
                status,
                LinkStatus::Fault { .. } | LinkStatus::EnrollmentEnded { .. }
            )) => panic!("expected a lease retry, the link settled as {:?}", *settled.unwrap()),
        }
    }

    pub(super) async fn wait_for_driver_poll(&self) {
        let (ack, observed) = oneshot::channel();
        self.barrier.send(ack).unwrap();
        observed.await.unwrap();
    }

    async fn settled_status(&mut self) -> LinkStatus {
        self.status
            .wait_for(|status| {
                matches!(
                    status,
                    LinkStatus::Connected { .. } | LinkStatus::EnrollmentEnded { .. }
                )
            })
            .await
            .unwrap()
            .clone()
    }

    pub(super) async fn wait_connected(&mut self) {
        let status = self.settled_status().await;
        assert!(
            matches!(status, LinkStatus::Connected { .. }),
            "renewal must reach a Central connection, got {status:?}"
        );
    }

    pub(super) async fn wait_ended(&mut self) -> EnrollmentEnd {
        match self.settled_status().await {
            LinkStatus::EnrollmentEnded { cause } => cause,
            status => panic!("expected the enrollment to end, got {status:?}"),
        }
    }

    /// No transient failure surfaced as a link fault or an ended enrollment.
    pub(super) fn assert_never_faulted(&self) {
        let seen = self.seen_statuses.lock().unwrap();
        assert!(
            !seen.iter().any(|status| matches!(
                status,
                LinkStatus::Fault { .. } | LinkStatus::EnrollmentEnded { .. }
            )),
            "{seen:?}"
        );
    }

    pub(super) async fn stored(&self) -> StoredEnrollment {
        self.store.read().await.unwrap()
    }

    /// The lease worker retires a refused key after the link reports the end,
    /// so wait on the store's own change notice for the ended row.
    pub(super) async fn wait_stored_ending(&self) -> StoredEnding {
        let mut changes = self.store.inner.subscribe_enrollment_changes();
        loop {
            changes.borrow_and_update();
            match self.stored().await {
                StoredEnrollment::Ended { why, key, .. } => {
                    assert_eq!(key, self.key);
                    return why;
                }
                StoredEnrollment::Active(_) => changes.changed().await.unwrap(),
                StoredEnrollment::Empty => panic!("the enrollment row was erased"),
            }
        }
    }

    /// The SQLite enrollment is active, at `generation`, holding `refresh`.
    pub(super) async fn assert_stored_refresh(&self, generation: u64, refresh: &str) {
        let StoredEnrollment::Active(binding) = self.stored().await else {
            panic!("the stored enrollment must stay active");
        };
        assert_eq!(binding.key(), self.key);
        assert_eq!(
            binding.generation,
            BindingGeneration::from_persisted(generation).unwrap()
        );
        assert_eq!(binding.credential.refresh_token.expose_secret(), refresh);
    }

    pub(super) fn acquisitions(&self) -> usize {
        self.acquisitions.load(Ordering::SeqCst)
    }

    pub(super) fn dials(&self) -> usize {
        self.dials.load(Ordering::SeqCst)
    }

    pub(super) async fn close(self) {
        self.shutdown.send_replace(true);
        drop(self.barrier);
        self.driver.await.unwrap();
        self.recorder.abort();
        self.lease.seal_ending_reports();
        self.lease
            .request_stop_by(self.clock.monotonic_now().after(Duration::from_secs(5)));
        let joined = self.lease.join().await.unwrap();
        assert_eq!(joined.worker, Ok(()));
        assert!(joined.unsettled_retirements.is_empty());
        self.store.inner.close().await.unwrap();
    }
}
