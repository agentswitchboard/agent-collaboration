//! The mint socket in front of the real person client, whose Sign-in answers a login
//! refresh late, after its caller left, or while the broker shuts down.
use super::{
    LOCAL, MACHINE, MACHINE_LOCAL_DATABASE, ORG, PERSON, UPSTREAM, local_enrollment::enrolled_mac,
    private_root, read_secret_frame, write_control,
};
use central_person_link_client::{
    FleetCredentialError, FleetCredentialStore, FleetTarget, PersonLinkClient,
    test_support::{
        fixture_authority::{
            ADMIN_AUDIENCE, CLIENT_ID, FixtureCredential, FixturePerson, INITIAL_SECONDS, IssuerKey,
        },
        fixture_signin::{FixtureCentral, RefreshGate, TestSignIn, TestTlsListener},
    },
};
use router_clock::{ManualClock, RuntimeClock};
use std::{
    io,
    path::Path,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use switchboard_machine_core_store::DaemonPeerGenerationStore;
use switchboard_router_broker::{
    BrokerRole,
    authority_projection::AuthorityProjectionHub,
    broker_transport::{BrokerServer, FixtureUidAuthenticator},
    broker_wire::{
        BrokerUpgradeAttemptOutcome, MintBearerRequest, MintBearerResponse, MintRefusalReason,
    },
    daemon_peer_registry::DaemonPeerRegistry,
    person_mint::PersonMintService,
    session_binding::SessionBindingHub,
};
use tempfile::TempDir;
use tokio::{
    net::{TcpListener, UnixStream},
    sync::Notify,
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

const CENTRAL: &str = "https://central.example.invalid";

fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}

/// A gateway's broker on one manual clock with the TLS Sign-in its person client uses. The
/// saved access token has expired, so the first mint refreshes the login.
struct GatewayBroker {
    root: TempDir,
    clock: Arc<ManualClock>,
    login: Arc<FixtureCredential>,
    signin: Arc<TestSignIn>,
    signin_task: JoinHandle<io::Result<()>>,
    shutdown: CancellationToken,
    broker: JoinHandle<io::Result<()>>,
}

impl GatewayBroker {
    async fn start() -> Self {
        let login = FixtureCredential::new();
        Self::start_saving_through(login.clone(), login).await
    }

    /// The person client reads and saves `login` through `store`.
    async fn start_saving_through(
        store: Arc<dyn FleetCredentialStore>,
        login: Arc<FixtureCredential>,
    ) -> Self {
        let root = private_root();
        let clock = Arc::new(ManualClock::new(
            chrono::DateTime::from_timestamp(INITIAL_SECONDS, 0).unwrap(),
        ));
        let (listener, certificate) =
            TestTlsListener::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
        let origin = format!("https://{}", listener.tcp.local_addr().unwrap());
        let signin = TestSignIn::new(
            clock.clone(),
            origin.clone(),
            Some(FixtureCentral {
                public_origin: CENTRAL.into(),
                upstream_origin: CENTRAL.into(),
            }),
            Arc::new(IssuerKey::generate()),
            login.clone(),
            FixturePerson {
                organization: ORG,
                person: PERSON,
                subject: UPSTREAM,
                policy: "fixture-policy",
                session: LOCAL,
            },
        );
        let signin_task = tokio::spawn(axum::serve(listener, signin.router()).into_future());
        let target = FleetTarget::from_json(
            &serde_json::to_vec(&serde_json::json!({
                "issuer": origin,
                "organizationId": ORG,
                "centralAdminAudience": ADMIN_AUDIENCE,
                "centralPublicOrigin": CENTRAL,
                "ownerFleetCliClientId": CLIENT_ID,
            }))
            .unwrap(),
        )
        .unwrap();
        let person_link =
            PersonLinkClient::with_trusted_root(target, store, clock.clone(), certificate).unwrap();
        let peer_generations =
            DaemonPeerGenerationStore::open(&root.path().join(MACHINE_LOCAL_DATABASE))
                .await
                .unwrap();
        let registry = Arc::new(
            DaemonPeerRegistry::new(
                MACHINE.parse().unwrap(),
                ORG.parse().unwrap(),
                clock.clone(),
                Box::new(peer_generations),
            )
            .unwrap(),
        );
        let server = BrokerServer::bind_fixture(
            &root.path().canonicalize().unwrap(),
            FixtureUidAuthenticator(BrokerRole::Gateway),
            Arc::new(AuthorityProjectionHub::new(
                MACHINE.parse().unwrap(),
                PERSON.parse().unwrap(),
            )),
            registry.clone(),
            Arc::new(PersonMintService::new(
                Some(Arc::new(person_link)),
                ORG.parse().unwrap(),
                PERSON.parse().unwrap(),
                clock.clone(),
            )),
            Arc::new(SessionBindingHub::new(&registry)),
            enrolled_mac(),
        )
        .unwrap();
        let shutdown = CancellationToken::new();
        let broker = tokio::spawn(server.serve(shutdown.clone()));
        Self {
            root,
            clock,
            login,
            signin,
            signin_task,
            shutdown,
            broker,
        }
    }

    /// Sends one mint request on a new connection.
    async fn ask(&self) -> UnixStream {
        let mut socket = UnixStream::connect(self.root.path().join("mint.sock"))
            .await
            .unwrap();
        write_control(
            &mut socket,
            &MintBearerRequest::MintPersonUpgradeBearer {
                protocol_version: 1,
                target_machine_id: UPSTREAM.parse().unwrap(),
                previous: BrokerUpgradeAttemptOutcome::Initial {},
            },
        )
        .await
        .unwrap();
        socket
    }

    /// Asks for a mint and returns once Sign-in has rotated the login but not yet replied.
    async fn ask_and_hold_the_refresh(&self) -> (UnixStream, Arc<RefreshGate>) {
        let gate = self.signin.hold_next_refresh();
        let socket = self.ask().await;
        gate.committed.notified().await;
        assert_eq!(self.login.document()["state"], "loginRequired");
        (socket, gate)
    }

    fn assert_successor_saved_after_one_refresh(&self) {
        assert!(self.signin.rotation_saved());
        assert_eq!(self.signin.evidence.lock().unwrap().refresh_attempts, 1);
    }

    async fn stop(self) {
        self.shutdown.cancel();
        self.broker.await.unwrap().unwrap();
        self.signin_task.abort();
    }
}

async fn assert_minted(mut socket: UnixStream) {
    let MintBearerResponse::Minted {
        target_machine_id,
        organization_id,
        person_id,
        ..
    } = read_secret_frame(&mut socket).await.unwrap()
    else {
        panic!("the mint was refused");
    };
    assert_eq!(target_machine_id.to_string(), UPSTREAM);
    assert_eq!(organization_id.to_string(), ORG);
    assert_eq!(person_id.to_string(), PERSON);
}

#[tokio::test]
async fn a_mint_whose_refresh_takes_five_seconds_succeeds() {
    let gateway = GatewayBroker::start().await;
    let (socket, gate) = gateway.ask_and_hold_the_refresh().await;

    gateway.clock.advance(seconds(5)).unwrap();
    gate.release.notify_one();

    assert_minted(socket).await;
    gateway.assert_successor_saved_after_one_refresh();
    gateway.stop().await;
}

#[tokio::test]
async fn a_refresh_that_outlasts_the_mint_deadline_still_saves_and_serves_the_next_mint() {
    let gateway = GatewayBroker::start().await;
    let (mut socket, gate) = gateway.ask_and_hold_the_refresh().await;

    gateway.clock.advance(seconds(15)).unwrap();
    // The gateway may retry this; it is not told that the login is gone.
    assert!(matches!(
        read_secret_frame(&mut socket).await.unwrap(),
        MintBearerResponse::Refused {
            reason: MintRefusalReason::ProviderUnavailable,
            ..
        }
    ));
    gateway.clock.advance(seconds(3)).unwrap();
    gate.release.notify_one();

    assert_minted(gateway.ask().await).await;
    gateway.assert_successor_saved_after_one_refresh();
    gateway.stop().await;
}

#[tokio::test]
async fn a_refresh_whose_gateway_disconnected_still_saves_and_serves_the_next_mint() {
    let gateway = GatewayBroker::start().await;
    let (socket, gate) = gateway.ask_and_hold_the_refresh().await;

    drop(socket);
    // The abandoned connection's own handler ends here, before Sign-in replies.
    gateway.clock.advance(seconds(15)).unwrap();
    gateway.clock.advance(seconds(3)).unwrap();
    gate.release.notify_one();

    assert_minted(gateway.ask().await).await;
    gateway.assert_successor_saved_after_one_refresh();
    gateway.stop().await;
}

#[tokio::test]
async fn shutdown_waits_for_the_running_refresh_to_save_its_successor() {
    let mut gateway = GatewayBroker::start().await;
    let (_socket, gate) = gateway.ask_and_hold_the_refresh().await;
    // Moves the drain's deadline off the refresh's own.
    gateway.clock.advance(seconds(1)).unwrap();
    let drain_deadline = gateway.clock.monotonic_now().after(seconds(30));

    gateway.shutdown.cancel();
    tokio::select! {
        biased;
        stopped = &mut gateway.broker => panic!("stopped with a refresh running: {stopped:?}"),
        () = gateway.clock.not_due_check_now(drain_deadline) => {}
    }
    gate.release.notify_one();
    (&mut gateway.broker).await.unwrap().unwrap();

    gateway.assert_successor_saved_after_one_refresh();
    gateway.signin_task.abort();
}

/// The fixture login, whose save of a new login blocks like a hung Keychain.
struct HungSuccessorSave {
    login: Arc<FixtureCredential>,
    started: Notify,
    released: Mutex<mpsc::Receiver<()>>,
}

impl FleetCredentialStore for HungSuccessorSave {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, FleetCredentialError> {
        self.login.load()
    }

    fn compare_and_save(
        &self,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), FleetCredentialError> {
        let incoming: serde_json::Value =
            serde_json::from_slice(replacement).map_err(|_| FleetCredentialError::Save)?;
        if incoming.get("state").and_then(serde_json::Value::as_str) == Some("ready") {
            self.started.notify_one();
            // A test that fails first drops the sender, which also ends this wait.
            let _ = self
                .released
                .lock()
                .map_err(|_| FleetCredentialError::Save)?
                .recv();
        }
        self.login.compare_and_save(expected, replacement)
    }

    fn refresh_lock_path(&self) -> &Path {
        self.login.refresh_lock_path()
    }
}

#[tokio::test]
async fn shutdown_waits_for_a_save_that_already_outlived_its_refresh() {
    let login = FixtureCredential::new();
    let (release, released) = mpsc::channel();
    let store = Arc::new(HungSuccessorSave {
        login: login.clone(),
        started: Notify::new(),
        released: Mutex::new(released),
    });
    let mut gateway = GatewayBroker::start_saving_through(store.clone(), login).await;
    let refresh_deadline = gateway.clock.monotonic_now().after(seconds(30));
    let _socket = gateway.ask().await;
    store.started.notified().await;
    gateway.clock.advance(seconds(30)).unwrap();
    // The refresh gives up on the save and ends in the poll that drops its last wait.
    for wait in gateway.clock.wait_registrations_since(0) {
        if wait.deadline == refresh_deadline {
            gateway.clock.wait_until_dropped(wait.id).await;
        }
    }

    let drain_deadline = gateway.clock.monotonic_now().after(seconds(30));
    gateway.shutdown.cancel();
    tokio::select! {
        biased;
        stopped = &mut gateway.broker => panic!("stopped with a save running: {stopped:?}"),
        () = gateway.clock.not_due_check_now(drain_deadline) => {}
    }
    assert_eq!(gateway.login.document()["state"], "loginRequired");
    release.send(()).unwrap();
    (&mut gateway.broker).await.unwrap().unwrap();

    gateway.assert_successor_saved_after_one_refresh();
    gateway.signin_task.abort();
}
