//! Forces the orderings that a caller of the client cannot arrange from outside.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    task::{Context, Poll, Waker},
};

use chrono::{DateTime, Utc};
use router_clock::{ClockNow, ManualClock};
use runtime_primitives::{Clock, SyncTime};
use tokio::sync::oneshot;

use super::*;
use crate::refresh_lock::acquire_refresh_lock;

/// Stands for "the Keychain call answered" in a flight's outcome.
const ANSWERED: PersonLinkError = PersonLinkError::Closed(1);
/// Stands for "the flight ran to its end".
const FLEW: PersonLinkError = PersonLinkError::Closed(2);

fn manual_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(DateTime::UNIX_EPOCH))
}

fn after_every_flight(clock: &ManualClock) -> ClockInstant {
    clock.monotonic_now().after(DETACHED_REFRESH_BUDGET * 10)
}

struct RefreshLock {
    guard: Arc<RefreshLockGuard>,
    _directory: tempfile::TempDir,
}

async fn refresh_lock(clock: &ManualClock) -> RefreshLock {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("central-login.lock");
    let guard = acquire_refresh_lock(&path, clock, after_every_flight(clock))
        .await
        .unwrap();
    RefreshLock {
        guard: Arc::new(guard),
        _directory: directory,
    }
}

/// A Keychain call that reports when it runs and then blocks until the test releases it.
fn held_call() -> (
    impl FnOnce() -> Result<(), FleetCredentialError> + Send + 'static,
    oneshot::Receiver<()>,
    mpsc::Sender<()>,
) {
    let (started, has_started) = oneshot::channel();
    let (release, released) = mpsc::channel();
    let call = move || {
        started.send(()).unwrap();
        // A test that fails first drops the sender, which also ends this wait.
        let _ = released.recv();
        Ok(())
    };
    (call, has_started, release)
}

fn state(shared: &CoordinatorShared) -> State {
    shared.lock().state.clone()
}

fn wait_for_state(shared: &CoordinatorShared, reached: impl Fn(&State) -> bool) {
    while !reached(&state(shared)) {
        std::thread::yield_now();
    }
}

const fn idle_with(late_blocking_op: Option<u64>) -> State {
    State::Idle { late_blocking_op }
}

async fn outcome(
    admission: Result<FlightAdmission, PersonLinkError>,
    clock: &ManualClock,
) -> PersonLinkError {
    let Ok(FlightAdmission::Answers(wait)) = admission else {
        panic!("the coordinator did not start or join a flight for this demand");
    };
    wait.settled(clock, after_every_flight(clock))
        .await
        .unwrap()
        .err()
        .unwrap()
}

/// Ends a wait at its deadline only once the held call has really finished and settled. The
/// timeout has then won, but it is recorded after the finish.
struct CallFinishesInsideTimeout {
    clock: Arc<ManualClock>,
    shared: Arc<CoordinatorShared>,
    release: Mutex<Option<mpsc::Sender<()>>>,
    timeout_won: AtomicBool,
}

impl Clock for CallFinishesInsideTimeout {
    fn now(&self) -> SyncTime {
        self.clock.now()
    }
}

impl ClockNow for CallFinishesInsideTimeout {
    fn utc_now(&self) -> DateTime<Utc> {
        self.clock.utc_now()
    }

    fn monotonic_now(&self) -> ClockInstant {
        self.clock.monotonic_now()
    }
}

impl RuntimeClock for CallFinishesInsideTimeout {
    fn sleep_until(&self, deadline: ClockInstant) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            self.clock.sleep_until(deadline).await;
            // From here to the return is one poll. The bounded call was polled before this
            // wait and was still running, so the timeout is what the flight sees next.
            let release = self.release.lock().unwrap().take().unwrap();
            release.send(()).unwrap();
            wait_for_state(&self.shared, |state| {
                matches!(
                    state,
                    State::Saving {
                        save_op_id: None,
                        late_blocking_op: None,
                        ..
                    }
                )
            });
            self.timeout_won.store(true, Ordering::SeqCst);
        })
    }
}

#[tokio::test]
async fn a_call_that_finishes_as_its_timeout_fires_keeps_its_answer_and_is_not_late() {
    let coordinator = RefreshCoordinator::new();
    let clock = manual_clock();
    let lock = refresh_lock(&clock).await;
    let guard = lock.guard.clone();
    let (call, started, release) = held_call();
    let racing = Arc::new(CallFinishesInsideTimeout {
        clock: clock.clone(),
        shared: coordinator.shared.clone(),
        release: Mutex::new(Some(release)),
        timeout_won: AtomicBool::new(false),
    });
    let racing_clock: Arc<dyn RuntimeClock> = racing.clone();
    let admission =
        coordinator.admit_or_join(&racing_clock, AccessDemand::Usable, |flight| async move {
            let answered = flight
                .run_keychain_step(KeychainStep::SaveSuccessor, &guard, call)
                .await;
            assert_eq!(answered, Ok(()));
            Err(ANSWERED)
        });
    started.await.unwrap();
    clock.advance(DETACHED_REFRESH_BUDGET).unwrap();

    assert_eq!(outcome(admission, &clock).await, ANSWERED);
    assert!(racing.timeout_won.load(Ordering::SeqCst));
    assert_eq!(state(&coordinator.shared), idle_with(None));

    // The clock never moves again: a call wrongly held as late would block this flight.
    let runtime_clock: Arc<dyn RuntimeClock> = clock.clone();
    let next = coordinator.admit_or_join(
        &runtime_clock,
        AccessDemand::Usable,
        |mut flight| async move {
            flight.wait_for_late_keychain_call().await?;
            Err(FLEW)
        },
    );
    assert_eq!(outcome(next, &clock).await, FLEW);
}

/// Leaves the coordinator idle with one save that timed out and still runs.
async fn leave_a_save_late(
    coordinator: &RefreshCoordinator,
    clock: &Arc<ManualClock>,
    guard: Arc<RefreshLockGuard>,
) -> mpsc::Sender<()> {
    let (call, started, release) = held_call();
    let runtime_clock: Arc<dyn RuntimeClock> = clock.clone();
    let admission =
        coordinator.admit_or_join(&runtime_clock, AccessDemand::Usable, |flight| async move {
            let answered = flight
                .run_keychain_step(KeychainStep::SaveSuccessor, &guard, call)
                .await;
            assert_eq!(answered, Err(KeychainStepFailure::TimedOut));
            Err(FLEW)
        });
    started.await.unwrap();
    clock.advance(DETACHED_REFRESH_BUDGET).unwrap();
    assert_eq!(outcome(admission, clock).await, FLEW);
    assert!(matches!(
        state(&coordinator.shared),
        State::Idle {
            late_blocking_op: Some(_)
        }
    ));
    release
}

/// Asks a drain, from inside the log call that reports a late call's end, whether it is over.
struct DrainAskedByTheLog {
    drain: Mutex<Pin<Box<dyn Future<Output = bool> + Send>>>,
    was_over: Mutex<Option<bool>>,
}

impl DrainAskedByTheLog {
    fn is_over(&self) -> bool {
        let mut poll_context = Context::from_waker(Waker::noop());
        let mut drain = self.drain.lock().unwrap();
        drain.as_mut().poll(&mut poll_context).is_ready()
    }
}

impl tracing::Subscriber for DrainAskedByTheLog {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event() && metadata.target().starts_with(env!("CARGO_CRATE_NAME"))
    }

    fn event(&self, _: &tracing::Event<'_>) {
        *self.was_over.lock().unwrap() = Some(self.is_over());
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::Id {
        tracing::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::Id, _: &tracing::Id) {}

    fn enter(&self, _: &tracing::Id) {}

    fn exit(&self, _: &tracing::Id) {}
}

#[tokio::test]
async fn a_late_calls_end_is_logged_before_a_drain_is_over() {
    let coordinator = Arc::new(RefreshCoordinator::new());
    let clock = manual_clock();
    let lock = refresh_lock(&clock).await;
    let release = leave_a_save_late(&coordinator, &clock, lock.guard.clone()).await;
    let drain = {
        let (coordinator, clock) = (coordinator.clone(), clock.clone());
        async move {
            let deadline = after_every_flight(&clock);
            coordinator.drain(clock.as_ref(), deadline).await
        }
    };
    let asked = Arc::new(DrainAskedByTheLog {
        drain: Mutex::new(Box::pin(drain)),
        was_over: Mutex::new(None),
    });
    assert!(!asked.is_over());
    tracing::subscriber::set_global_default(asked.clone()).unwrap();

    release.send(()).unwrap();
    wait_for_state(&coordinator.shared, |state| {
        matches!(
            state,
            State::Draining {
                late_blocking_op: None,
                ..
            }
        )
    });

    // Whoever sees the call as ended can also read how it ended.
    assert_eq!(*asked.was_over.lock().unwrap(), Some(false));
    assert!(asked.is_over());
}

#[tokio::test]
async fn a_late_call_that_ends_before_the_next_flight_first_waits_still_wakes_it() {
    let coordinator = RefreshCoordinator::new();
    let clock = manual_clock();
    let lock = refresh_lock(&clock).await;
    let release = leave_a_save_late(&coordinator, &clock, lock.guard.clone()).await;
    let runtime_clock: Arc<dyn RuntimeClock> = clock.clone();

    // This runtime has one thread, so the new flight is not polled before the await below.
    let admission = coordinator.admit_or_join(
        &runtime_clock,
        AccessDemand::Usable,
        |mut flight| async move {
            flight.wait_for_late_keychain_call().await?;
            Err(FLEW)
        },
    );
    release.send(()).unwrap();
    wait_for_state(&coordinator.shared, |state| {
        matches!(
            state,
            State::Refreshing {
                late_blocking_op: None,
                ..
            }
        )
    });
    let released_at = clock.monotonic_now();

    // The clock never moves again: a missed wake would hang here, not time out.
    assert_eq!(outcome(admission, &clock).await, FLEW);
    assert_eq!(clock.monotonic_now(), released_at);
}

#[tokio::test]
async fn a_refused_tokens_replacement_is_not_answered_by_a_refresh_for_any_usable_token() {
    let coordinator = RefreshCoordinator::new();
    let runtime_clock: Arc<dyn RuntimeClock> = manual_clock();
    let started = coordinator.admit_or_join(&runtime_clock, AccessDemand::Usable, |_| {
        std::future::pending()
    });
    assert!(matches!(started, Ok(FlightAdmission::Answers(_))));

    let join = |demand| {
        coordinator.admit_or_join(&runtime_clock, demand, |_| -> std::future::Pending<_> {
            panic!("a second flight started beside the active one")
        })
    };
    assert!(matches!(
        join(AccessDemand::Usable),
        Ok(FlightAdmission::Answers(_))
    ));
    // That refresh may find the refused token still saved and return it.
    assert!(matches!(
        join(AccessDemand::ReplacingRejected("refused".to_owned().into())),
        Ok(FlightAdmission::MustSettleFirst(_))
    ));
}

#[tokio::test]
async fn a_drain_that_begins_inside_an_admission_waits_for_that_flight_and_admits_no_other() {
    let coordinator = RefreshCoordinator::new();
    let clock = manual_clock();
    let runtime_clock: Arc<dyn RuntimeClock> = clock.clone();
    let deadline = after_every_flight(&clock);
    let (finish, finishes) = oneshot::channel::<()>();
    let mut poll_context = Context::from_waker(Waker::noop());
    let mut drained = Box::pin(coordinator.drain(clock.as_ref(), deadline));

    let admission = coordinator.admit_or_join(&runtime_clock, AccessDemand::Usable, |_| {
        // This flight is admitted, but its task does not exist yet.
        assert_eq!(drained.as_mut().poll(&mut poll_context), Poll::Pending);
        let refused = coordinator.admit_or_join(&runtime_clock, AccessDemand::Usable, |_| async {
            Err(ANSWERED)
        });
        assert!(matches!(refused, Err(PersonLinkError::ConnectionState)));
        async {
            finishes.await.unwrap();
            Err(FLEW)
        }
    });
    assert_eq!(drained.as_mut().poll(&mut poll_context), Poll::Pending);
    finish.send(()).unwrap();

    assert!(drained.await);
    assert_eq!(outcome(admission, &clock).await, FLEW);
}

#[tokio::test]
async fn a_drain_that_closes_admission_first_starts_no_flight() {
    let coordinator = RefreshCoordinator::new();
    let clock = manual_clock();
    let runtime_clock: Arc<dyn RuntimeClock> = clock.clone();

    assert!(
        coordinator
            .drain(clock.as_ref(), clock.monotonic_now())
            .await
    );
    let mut started_a_flight = false;
    let refused = coordinator.admit_or_join(&runtime_clock, AccessDemand::Usable, |_| {
        started_a_flight = true;
        async { Err(FLEW) }
    });

    assert!(matches!(refused, Err(PersonLinkError::ConnectionState)));
    assert!(!started_a_flight);
    assert!(
        coordinator
            .drain(clock.as_ref(), clock.monotonic_now())
            .await
    );
}

#[tokio::test]
async fn a_drain_waits_for_a_load_without_the_lock_whose_caller_went_away() {
    let coordinator = RefreshCoordinator::new();
    let clock = manual_clock();
    let deadline = after_every_flight(&clock);
    let (load, started, release) = held_call();
    tokio::select! {
        biased;
        answered = coordinator.load_without_lock(clock.as_ref(), deadline, load) => {
            panic!("the held load ended: {answered:?}")
        }
        started = started => started.unwrap(),
    }

    let mut poll_context = Context::from_waker(Waker::noop());
    let mut drained = Box::pin(coordinator.drain(clock.as_ref(), deadline));
    assert_eq!(drained.as_mut().poll(&mut poll_context), Poll::Pending);
    release.send(()).unwrap();
    assert!(drained.await);
}

#[tokio::test]
async fn a_flight_that_panics_beside_its_running_call_frees_the_slot_and_keeps_the_call_late() {
    let coordinator = RefreshCoordinator::new();
    let clock = manual_clock();
    let lock = refresh_lock(&clock).await;
    let guard = lock.guard.clone();
    let runtime_clock: Arc<dyn RuntimeClock> = clock.clone();
    let (call, started, release) = held_call();

    let admission =
        coordinator.admit_or_join(&runtime_clock, AccessDemand::Usable, |flight| async move {
            tokio::select! {
                biased;
                _ = flight.run_keychain_step(KeychainStep::SaveSuccessor, &guard, call) => Err(ANSWERED),
                _ = started => panic!("deliberate: this flight ends with its call running"),
            }
        });

    assert_eq!(
        outcome(admission, &clock).await,
        PersonLinkError::ConnectionState
    );
    assert!(matches!(
        state(&coordinator.shared),
        State::Idle {
            late_blocking_op: Some(_)
        }
    ));
    release.send(()).unwrap();
    wait_for_state(&coordinator.shared, |state| *state == idle_with(None));
}
