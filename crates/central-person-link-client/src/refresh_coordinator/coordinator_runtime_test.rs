//! Forces the orderings that a caller of the client cannot arrange from outside.

use std::{pin::pin, sync::mpsc, task::Poll};

use chrono::DateTime;
use router_clock::ManualClock;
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
    impl FnOnce() + Send + 'static,
    oneshot::Receiver<()>,
    mpsc::Sender<()>,
) {
    let (started, has_started) = oneshot::channel();
    let (release, released) = mpsc::channel();
    let call = move || {
        started.send(()).unwrap();
        // A test that fails first drops the sender, which also ends this wait.
        let _ = released.recv();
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

#[tokio::test]
async fn a_call_that_finishes_as_its_timeout_fires_keeps_its_answer_and_is_not_late() {
    let coordinator = RefreshCoordinator::new();
    let clock = manual_clock();
    let runtime_clock: Arc<dyn RuntimeClock> = clock.clone();
    let lock = refresh_lock(&clock).await;
    let guard = lock.guard.clone();
    let (call, started, release) = held_call();
    let admission =
        coordinator.admit_or_join(&runtime_clock, AccessDemand::Usable, |flight| async move {
            let answered = flight
                .run_keychain_step(KeychainStep::SaveSuccessor, &guard, call)
                .await;
            assert_eq!(answered, Ok(()));
            Err(ANSWERED)
        });
    started.await.unwrap();

    // The call's thread has recorded its finish but has not yet handed back its answer.
    {
        let mut cell = coordinator.shared.lock();
        let State::Saving {
            save_op_id: Some(op_id),
            ..
        } = cell.state
        else {
            panic!("the save is not running");
        };
        let finished = coordinator
            .shared
            .apply(&mut cell, Event::BlockingOpFinished { op_id });
        assert_eq!(finished, Some(Vec::new()));
    }
    // This runtime has one thread, so the flight meets its timeout during these yields.
    clock.advance(DETACHED_REFRESH_BUDGET).unwrap();
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    release.send(()).unwrap();

    assert_eq!(outcome(admission, &clock).await, ANSWERED);
    assert_eq!(state(&coordinator.shared), idle_with(None));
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
async fn a_flight_admitted_before_the_drain_is_waited_for_and_admission_stays_closed() {
    let coordinator = RefreshCoordinator::new();
    let clock = manual_clock();
    let runtime_clock: Arc<dyn RuntimeClock> = clock.clone();
    let (finish, finishes) = oneshot::channel::<()>();
    let admission = coordinator.admit_or_join(&runtime_clock, AccessDemand::Usable, |_| async {
        finishes.await.unwrap();
        Err(FLEW)
    });

    let mut drained = pin!(coordinator.drain(clock.as_ref(), after_every_flight(&clock)));
    let first_poll = std::future::poll_fn(|cx| Poll::Ready(drained.as_mut().poll(cx))).await;
    assert_eq!(first_poll, Poll::Pending);
    assert!(matches!(
        coordinator.admit_or_join(&runtime_clock, AccessDemand::Usable, |_| async {
            Err(ANSWERED)
        }),
        Err(PersonLinkError::ConnectionState)
    ));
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
