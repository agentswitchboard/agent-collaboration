//! A login refresh outlives the caller that started it: what Sign-in issued is saved, the
//! next caller uses it, and the old refresh token is never sent twice.
//!
//! These Sign-in fixtures have no Central, so `MintRefused(503)` means that Sign-in accepted
//! the caller's access token.

use std::{
    fs::{File, TryLockError},
    path::Path,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

use axum::{
    extract::Request,
    http::StatusCode,
    middleware::{Next, from_fn},
    response::IntoResponse,
};
use central_person_link_client::{
    FleetCredentialError, FleetCredentialStore, PersonLinkClient, PersonLinkError,
    test_support::{
        fixture_authority::{FixtureCredential, IssuerKey},
        fixture_signin::TestSignIn,
    },
};
use chrono::{DateTime, Utc};
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use runtime_primitives::{Clock, SyncTime};
use tokio::sync::Notify;
use workspace_ids::MachineId;
use zeroize::Zeroizing;

use super::{PERSON, test_issuer::TestIssuer};

/// How long one refresh may run, whoever asked for it.
const REFRESH_BUDGET: Duration = Duration::from_secs(30);

fn accepted_by_signin() -> PersonLinkError {
    PersonLinkError::MintRefused(StatusCode::SERVICE_UNAVAILABLE)
}

/// Asks for a gateway credential and returns how that ended.
async fn mint(
    client: &PersonLinkClient,
    clock: &ManualClock,
    patience: Duration,
) -> PersonLinkError {
    let machine: MachineId = "019f0000-0000-7000-8000-00000000c001".parse().unwrap();
    client
        .mint_tui_gateway_upgrade(&machine, clock.monotonic_now().after(patience))
        .await
        .err()
        .unwrap()
}

fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}

#[tokio::test]
async fn a_refresh_whose_caller_timed_out_saves_the_successor_for_the_next_caller() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());
    let gate = signin.hold_next_refresh();
    let client = issuer.client(store.clone());

    let (gave_up, ()) = tokio::join!(mint(&client, &issuer.clock, seconds(2)), async {
        gate.committed.notified().await;
        issuer.clock.advance(seconds(2)).unwrap();
    });
    assert_eq!(gave_up, PersonLinkError::Deadline);
    issuer.clock.advance(seconds(2)).unwrap();
    gate.release.notify_one();

    assert_eq!(
        mint(&client, &issuer.clock, seconds(15)).await,
        accepted_by_signin()
    );
    assert!(signin.rotation_saved());
    let reopened = issuer.client(store);
    assert_eq!(
        mint(&reopened, &issuer.clock, seconds(15)).await,
        accepted_by_signin()
    );
    assert_eq!(signin.evidence.lock().unwrap().refresh_attempts, 1);
}

#[tokio::test]
async fn a_refresh_whose_caller_went_away_saves_the_successor_for_the_next_caller() {
    let mut issuer = TestIssuer::new().await;
    let store = FixtureCredential::new();
    let signin = issuer.refresh_routes(store.clone());
    let gate = signin.hold_next_refresh();
    let client = issuer.client(store);

    tokio::select! {
        biased;
        ended = mint(&client, &issuer.clock, seconds(15)) => panic!("the held mint ended: {ended}"),
        () = gate.committed.notified() => {}
    }
    gate.release.notify_one();

    assert_eq!(
        mint(&client, &issuer.clock, seconds(15)).await,
        accepted_by_signin()
    );
    assert!(signin.rotation_saved());
    assert_eq!(signin.evidence.lock().unwrap().refresh_attempts, 1);
}

/// Holds the next gateway-credential request until released, then refuses it with `401`.
#[derive(Default)]
struct RefusedMint {
    armed: Mutex<bool>,
    arrived: Notify,
    refuse: Notify,
}

/// The fixture item, whose save of a new login blocks like a hung Keychain.
struct HungSuccessorSave {
    item: Arc<FixtureCredential>,
    started: Notify,
    released: Mutex<mpsc::Receiver<()>>,
}

impl HungSuccessorSave {
    fn around(item: Arc<FixtureCredential>) -> (Arc<Self>, mpsc::Sender<()>) {
        let (release, released) = mpsc::channel();
        let store = Arc::new(Self {
            item,
            started: Notify::new(),
            released: Mutex::new(released),
        });
        (store, release)
    }

    /// Whether another process could take the refresh lock now.
    fn refresh_lock_is_free(&self) -> bool {
        let attempt = File::open(self.refresh_lock_path()).unwrap().try_lock();
        assert!(!matches!(attempt, Err(TryLockError::Error(_))));
        attempt.is_ok()
    }
}

impl FleetCredentialStore for HungSuccessorSave {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, FleetCredentialError> {
        self.item.load()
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
        self.item.compare_and_save(expected, replacement)
    }

    fn refresh_lock_path(&self) -> &Path {
        self.item.refresh_lock_path()
    }
}

/// Spends the refresh token and leaves the save of its successor running past its deadline.
async fn leave_the_successor_save_running(
    client: &PersonLinkClient,
    clock: &ManualClock,
    store: &HungSuccessorSave,
) {
    let (ended, ()) = tokio::join!(mint(client, clock, seconds(120)), async {
        store.started.notified().await;
        clock.advance(REFRESH_BUDGET).unwrap();
    });
    // Not a request to sign in again: the successor may still be saved.
    assert_eq!(
        ended,
        PersonLinkError::Credential(FleetCredentialError::Save)
    );
    assert!(!store.refresh_lock_is_free());
}

#[tokio::test]
async fn a_save_that_outlives_its_refresh_keeps_the_lock_and_the_next_refresh_waits_for_it() {
    let mut issuer = TestIssuer::new().await;
    let item = FixtureCredential::new();
    let signin = issuer.refresh_routes(item.clone());
    let (store, release) = HungSuccessorSave::around(item);
    let client = issuer.client(store.clone());
    let clock = &issuer.clock;
    leave_the_successor_save_running(&client, clock, &store).await;

    // One more refresh budget passes and the save still runs.
    let next_deadline = clock.monotonic_now().after(REFRESH_BUDGET);
    let (second, ()) = tokio::join!(mint(&client, clock, seconds(120)), async {
        clock.not_due_check_now(next_deadline).await;
        clock.advance(REFRESH_BUDGET).unwrap();
    });
    assert_eq!(second, PersonLinkError::Deadline);
    assert!(!store.refresh_lock_is_free());

    // The save ends while the third refresh waits. The clock stays where it is.
    let next_deadline = clock.monotonic_now().after(REFRESH_BUDGET);
    let (third, ()) = tokio::join!(mint(&client, clock, seconds(120)), async {
        clock.not_due_check_now(next_deadline).await;
        release.send(()).unwrap();
    });
    assert_eq!(third, accepted_by_signin());
    assert!(signin.rotation_saved());
    assert_eq!(signin.evidence.lock().unwrap().refresh_attempts, 1);
}

/// The issuer's clock, counting how often the client reads the elapsed time.
struct ReadCountingClock {
    clock: Arc<ManualClock>,
    elapsed_reads: AtomicUsize,
}

impl Clock for ReadCountingClock {
    fn now(&self) -> SyncTime {
        self.clock.now()
    }
}

impl RuntimeClock for ReadCountingClock {
    fn utc_now(&self) -> DateTime<Utc> {
        self.clock.utc_now()
    }

    fn monotonic_now(&self) -> ClockInstant {
        self.elapsed_reads.fetch_add(1, Ordering::SeqCst);
        self.clock.monotonic_now()
    }

    fn sleep_until(&self, deadline: ClockInstant) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.clock.sleep_until(deadline)
    }
}

#[tokio::test]
async fn a_caller_replacing_a_refused_token_reads_the_login_again_after_the_active_refresh() {
    let mut issuer = TestIssuer::new().await;
    let item = FixtureCredential::new();
    let signin = TestSignIn::new(
        issuer.clock.clone(),
        issuer.origin.clone(),
        None,
        Arc::new(IssuerKey::generate()),
        item.clone(),
        PERSON,
    );
    let refused = Arc::new(RefusedMint::default());
    let holding = refused.clone();
    issuer.serve(
        signin
            .router()
            .layer(from_fn(move |request: Request, next: Next| {
                let refused = holding.clone();
                async move {
                    if request.uri().path().ends_with("/tui-gateway-token")
                        && std::mem::take(&mut *refused.armed.lock().unwrap())
                    {
                        refused.arrived.notify_one();
                        refused.refuse.notified().await;
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    next.run(request).await
                }
            })),
    );
    let (store, release) = HungSuccessorSave::around(item);
    let counting = Arc::new(ReadCountingClock {
        clock: issuer.clock.clone(),
        elapsed_reads: AtomicUsize::new(0),
    });
    let client = issuer.client_on(counting.clone(), &issuer.origin, store.clone());
    let clock = &issuer.clock;
    // The first login's save is let through at once.
    release.send(()).unwrap();
    assert_eq!(
        mint(&client, clock, seconds(15)).await,
        accepted_by_signin()
    );
    store.started.notified().await;
    // 61 s remain, so this caller still uses the saved token; a second later nobody may.
    clock.advance(seconds(239)).unwrap();
    *refused.armed.lock().unwrap() = true;

    let (replacing, usable, ()) = tokio::join!(
        mint(&client, clock, seconds(120)),
        async {
            refused.arrived.notified().await;
            clock.advance(seconds(1)).unwrap();
            mint(&client, clock, seconds(120)).await
        },
        async {
            // The active refresh has spent the token and hangs in its save.
            store.started.notified().await;
            let reads = counting.elapsed_reads.load(Ordering::SeqCst);
            refused.refuse.notify_one();
            // Everything else is blocked, so the next read is the refused caller checking its
            // deadline. It meets the active refresh in that same poll.
            while counting.elapsed_reads.load(Ordering::SeqCst) == reads {
                tokio::task::yield_now().await;
            }
            clock.advance(REFRESH_BUDGET).unwrap();
            // It did not take that refresh's failure as its answer, but started its own.
            clock
                .not_due_check_now(clock.monotonic_now().after(REFRESH_BUDGET))
                .await;
            release.send(()).unwrap();
        }
    );

    assert_eq!(
        usable,
        PersonLinkError::Credential(FleetCredentialError::Save)
    );
    assert_eq!(replacing, accepted_by_signin());
    assert!(signin.rotation_saved());
    assert_eq!(signin.evidence.lock().unwrap().refresh_attempts, 2);
}

#[tokio::test]
async fn a_drain_waits_for_a_save_that_outlived_its_refresh_up_to_its_own_deadline() {
    let mut issuer = TestIssuer::new().await;
    let item = FixtureCredential::new();
    let signin = issuer.refresh_routes(item.clone());
    let (store, release) = HungSuccessorSave::around(item);
    let client = issuer.client(store.clone());
    let clock = &issuer.clock;
    leave_the_successor_save_running(&client, clock, &store).await;

    let short = clock.monotonic_now().after(seconds(5));
    let (drained, ()) = tokio::join!(client.drain_refreshes(short), async {
        clock.not_due_check_now(short).await;
        clock.advance(seconds(5)).unwrap();
    });
    assert!(!drained);
    assert!(!store.refresh_lock_is_free());

    let long = clock.monotonic_now().after(REFRESH_BUDGET);
    let (drained, ()) = tokio::join!(client.drain_refreshes(long), async {
        clock.not_due_check_now(long).await;
        release.send(()).unwrap();
    });
    assert!(drained);
    assert!(signin.rotation_saved());
    assert!(store.refresh_lock_is_free());
}
