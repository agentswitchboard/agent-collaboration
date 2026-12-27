//! A change of login on an account whose worker runs.
use super::*;

/// Stops doors, and counts the signals each got.
#[derive(Default)]
struct Stopper {
    signals: Mutex<Vec<Door>>,
    /// Whether a program takes its time to end, until the test lets it.
    slow: bool,
    ending: Mutex<Option<WorkerGone>>,
}
impl WorkerStopper<Door> for Stopper {
    fn stop(&self, door: Door, gone: WorkerGone) {
        door.kill();
        self.signals.lock().unwrap().push(door);
        if self.slow {
            *self.ending.lock().unwrap() = Some(gone);
        } else {
            gone.report();
        }
    }
}

/// Poll a sign-in until it looks again in half a second.
async fn sign_in_waits(rig: &Rig, sign_in: Pin<&mut impl Future<Output: std::fmt::Debug>>) {
    let look = rig.clock.monotonic_now() + Duration::from_millis(500);
    tokio::select! {
        biased;
        ended = sign_in => panic!("the sign-in did not wait: {ended:?}"),
        () = rig.clock.not_due_check_now(look) => {}
    }
}

/// A turn that runs for a day is finished, then the worker gets one signal, although two
/// sign-ins wait. Meanwhile the account takes no new work and another one does.
#[tokio::test]
async fn signing_in_again_waits_for_a_day_long_turn_and_stops_the_worker_once() {
    let rig = Rig::new();
    let working = rig.create(1, "working").await;
    let elsewhere = rig.create(2, "elsewhere").await;
    let turn = rig
        .pool
        .admit_dispatch(&working, PinnedModelLimit::AnyBucket)
        .await
        .unwrap();
    *rig.boot.busy.lock().unwrap() = Some("working".to_owned());
    let stopper = Stopper::default();
    let told = Mutex::new(Vec::new());
    let waiting = |session: &str| told.lock().unwrap().push(session.to_owned());
    let started = Mutex::new(Vec::new());
    let mut first = Box::pin(rig.pool.change_login(profile(1), &stopper, waiting, async {
        assert!(
            !rig.boot.is_live(),
            "no worker exists while the login changes"
        );
        started.lock().unwrap().push(1);
    }));
    let mut second = Box::pin(rig.pool.change_login(profile(1), &stopper, waiting, async {
        started.lock().unwrap().push(2);
    }));
    sign_in_waits(&rig, first.as_mut()).await;
    assert!(futures_poll(second.as_mut()).is_pending());

    let refused = rig
        .pool
        .admit_dispatch(&working, PinnedModelLimit::AnyBucket)
        .await;
    assert!(matches!(refused, Err(WorkerPoolError::SigningIn(_))));
    *rig.accounts.next.lock().unwrap() = profile(1);
    assert!(matches!(
        rig.begin_create().await.map(|_| ()),
        Err(WorkerPoolError::SigningIn(_))
    ));
    assert!(matches!(
        rig.pool
            .running_worker(profile(1), rig.spawner.clone())
            .await
            .map(|_| ()),
        Err(WorkerPoolError::SigningIn(_))
    ));
    rig.pool
        .admit_dispatch(&elsewhere, PinnedModelLimit::AnyBucket)
        .await
        .unwrap();

    rig.clock.advance(DAY).unwrap();
    sign_in_waits(&rig, first.as_mut()).await;
    assert!(rig.boot.is_live() && started.lock().unwrap().is_empty());
    // The turn ended, but its operation still holds the account.
    *rig.boot.busy.lock().unwrap() = None;
    rig.clock.advance(Duration::from_millis(500)).unwrap();
    sign_in_waits(&rig, first.as_mut()).await;
    drop(turn);
    rig.clock.advance(Duration::from_millis(500)).unwrap();
    first.await.unwrap();
    second.await.unwrap();
    assert_eq!(*started.lock().unwrap(), [1, 2]);
    assert_eq!(stopper.signals.lock().unwrap().len(), 1);
    assert_eq!(*told.lock().unwrap(), ["working"]);

    // The next use starts a new worker at once: a planned stop is no crash.
    assert!(rig.pool.door_for(&working).is_none());
    let ticket = rig.begin_load(&working).await.unwrap().unwrap();
    ticket.confirm().unwrap();
    assert!(!Arc::ptr_eq(
        &rig.pool.door_for(&working).unwrap().live,
        &rig.boot.live
    ));
    assert!(rig.pool.door_for(&elsewhere).is_some());
}

/// A create in progress ends first, and a cancelled sign-in leaves the account as it was.
#[tokio::test]
async fn a_sign_in_waits_for_a_create_and_a_cancelled_one_changes_nothing() {
    let rig = Rig::new();
    let named = session("named");
    let (_, ticket) = rig.begin_create().await.unwrap();
    let stopper = Stopper::default();
    let mut sign_in = Box::pin(rig.pool.change_login(profile(1), &stopper, |_| {}, async {
        panic!("a cancelled sign-in changed the login")
    }));
    sign_in_waits(&rig, sign_in.as_mut()).await;
    ticket.settle(&named).await.unwrap();
    drop(sign_in);
    assert!(rig.boot.is_live());
    rig.pool
        .admit_dispatch(&named, PinnedModelLimit::AnyBucket)
        .await
        .unwrap();
    assert!(stopper.signals.lock().unwrap().is_empty());
}

/// The sign-in is cancelled after the old program got its signal and before it ended. No
/// program starts beside it, and the next sign-in waits for it as well.
#[tokio::test]
async fn a_sign_in_cancelled_during_the_stop_keeps_the_account_closed_until_the_program_is_gone() {
    let rig = Rig::new();
    let session = rig.create(1, "saved").await;
    let stopper = Stopper {
        slow: true,
        ..Stopper::default()
    };
    let changed = Mutex::new(0);
    let change = || async { *changed.lock().unwrap() += 1 };
    let mut cancelled = Box::pin(
        rig.pool
            .change_login(profile(1), &stopper, |_| {}, change()),
    );
    assert!(futures_poll(cancelled.as_mut()).is_pending());
    assert_eq!(stopper.signals.lock().unwrap().len(), 1);
    drop(cancelled);

    let starts = rig.spawner.started.lock().unwrap().len();
    let closed = |refused: WorkerPoolError| matches!(refused, WorkerPoolError::SigningIn(_));
    assert!(rig.begin_load(&session).await.is_err_and(closed));
    let worker = rig
        .pool
        .running_worker(profile(1), rig.spawner.clone())
        .await;
    assert!(worker.is_err_and(closed));
    let mut next = Box::pin(
        rig.pool
            .change_login(profile(1), &stopper, |_| {}, change()),
    );
    assert!(futures_poll(next.as_mut()).is_pending());
    assert_eq!(*changed.lock().unwrap(), 0);
    assert_eq!(rig.spawner.started.lock().unwrap().len(), starts);

    let gone = stopper.ending.lock().unwrap().take().unwrap();
    gone.report();
    next.await.unwrap();
    assert_eq!(*changed.lock().unwrap(), 1);
    assert_eq!(stopper.signals.lock().unwrap().len(), 1);
    let ticket = rig.begin_load(&session).await.unwrap().unwrap();
    ticket.confirm().unwrap();
    assert_eq!(rig.spawner.started.lock().unwrap().len(), starts + 1);
}

/// A sign-in on an account whose worker only starts. It answers what the waiting create
/// got, and the login changed once no program was left.
async fn signs_in_during_a_start(
    rig: &Rig,
    create: Pin<&mut impl Future<Output = Result<(Door, Create), WorkerPoolError>>>,
    during: impl AsyncFnOnce(),
) {
    let stopper = Stopper::default();
    let changed = AtomicBool::new(false);
    let mut sign_in = Box::pin(rig.pool.change_login(profile(2), &stopper, |_| {}, async {
        changed.store(true, Ordering::SeqCst);
    }));
    sign_in_waits(rig, sign_in.as_mut()).await;
    during().await;
    let refused = create.await.map(|_| ());
    assert!(matches!(refused, Err(WorkerPoolError::SigningIn(_))));
    assert!(!changed.load(Ordering::SeqCst));
    // The clock moves once, to the sign-in's own next look, and through no pause.
    rig.clock.advance(Duration::from_millis(500)).unwrap();
    sign_in.await.unwrap();
    assert!(changed.load(Ordering::SeqCst));
    assert!(stopper.signals.lock().unwrap().is_empty());
}

/// The next create starts a worker without waiting, so the clock may stand still.
async fn the_next_create_starts_at_once(rig: &Rig) {
    let paused = rig.pool.state().restart_at.contains_key(&profile(2));
    assert!(!paused, "a start that a sign-in ended is no crash");
    rig.begin_create().await.unwrap();
}

/// The start would try for 15 seconds. The sign-in does not wait for that, and the create
/// hears why it has to come again.
#[tokio::test]
async fn a_sign_in_ends_the_pause_between_two_starts() {
    let rig = Rig::new();
    rig.spawner
        .plans([1, 2, 3, 4].map(|_| Plan::Fails("no such model")));
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut create = Box::pin(rig.begin_create());
    assert!(futures_poll(create.as_mut()).is_pending());
    rig.start_pauses_for(Duration::from_secs(1)).await;
    signs_in_during_a_start(&rig, create.as_mut(), async || {}).await;
    assert_eq!(*rig.spawner.asked.borrow(), 1);
}

/// The program is up when the sign-in has begun. It is never published, and the login
/// changes only after it ended.
#[tokio::test]
async fn a_worker_that_starts_during_a_sign_in_is_stopped_before_the_login_changes() {
    let rig = Rig::new();
    let released = Arc::new(tokio::sync::Notify::new());
    rig.spawner.plans([Plan::StartsWhen(released.clone())]);
    rig.spawner.stops_slowly.store(true, Ordering::SeqCst);
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut create = Box::pin(rig.begin_create());
    assert!(futures_poll(create.as_mut()).is_pending());
    rig.spawner.asked_at_least(1).await;
    signs_in_during_a_start(&rig, create.as_mut(), async || {
        released.notify_one();
        rig.spawner.asked_to_stop.notified().await;
        // Still the account's start, so the sign-in goes on waiting.
        assert!(rig.pool.state().starts.contains_key(&profile(2)));
        assert_eq!(rig.pool.live_doors().len(), 1, "only the other account");
        rig.spawner.stops_slowly.store(false, Ordering::SeqCst);
        let gone = rig.spawner.stopping.lock().unwrap().pop().unwrap();
        gone.report();
    })
    .await;
    the_next_create_starts_at_once(&rig).await;
}

/// Antigravity's doors refuse to start while their account signs in, which looks like any
/// failed start. It ends the start as well, and is not tried five times.
#[tokio::test]
async fn a_start_that_fails_during_a_sign_in_is_not_tried_again() {
    let rig = Rig::new();
    let released = Arc::new(tokio::sync::Notify::new());
    rig.spawner
        .plans([Plan::FailsWhen(released.clone(), "the door is closed")]);
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut create = Box::pin(rig.begin_create());
    assert!(futures_poll(create.as_mut()).is_pending());
    rig.spawner.asked_at_least(1).await;
    signs_in_during_a_start(&rig, create.as_mut(), async || released.notify_one()).await;
    assert_eq!(*rig.spawner.asked.borrow(), 1);
    the_next_create_starts_at_once(&rig).await;
}

/// A quota check holds its account like a turn does: the worker it uses is not stopped
/// below it.
#[tokio::test]
async fn a_sign_in_waits_for_a_check_on_the_worker() {
    let rig = Rig::new();
    let (door, checking) = rig
        .pool
        .running_worker(profile(1), rig.spawner.clone())
        .await
        .unwrap();
    let stopper = Stopper::default();
    let mut sign_in =
        Box::pin(
            rig.pool
                .change_login(profile(1), &stopper, |_| {}, std::future::ready(())),
        );
    sign_in_waits(&rig, sign_in.as_mut()).await;
    assert!(door.is_live());
    drop(checking);
    rig.clock.advance(Duration::from_millis(500)).unwrap();
    sign_in.await.unwrap();
    assert!(!door.is_live());
}

/// The account's program ended by itself. A sign-in waits until it is gone, like a start.
#[tokio::test]
async fn a_sign_in_waits_until_an_ended_program_is_gone() {
    let rig = Rig::new();
    rig.boot.kill();
    let ended = rig.pool.on_worker_exited(profile(1), rig.boot_epoch);
    let (_, gone) = ended.unwrap();
    let stopper = Stopper::default();
    let mut sign_in =
        Box::pin(
            rig.pool
                .change_login(profile(1), &stopper, |_| {}, std::future::ready(())),
        );
    sign_in_waits(&rig, sign_in.as_mut()).await;
    gone.report();
    rig.clock.advance(Duration::from_millis(500)).unwrap();
    sign_in.await.unwrap();
    assert!(stopper.signals.lock().unwrap().is_empty());
}

/// A person works in a terminal on the account's program. Only the program knows of that turn.
#[tokio::test]
async fn a_sign_in_waits_for_work_that_only_the_program_knows() {
    let rig = Rig::new();
    *rig.boot.known_to_program.lock().unwrap() = Some("terminal".to_owned());
    let stopper = Stopper::default();
    let told = Mutex::new(Vec::new());
    let waiting = |session: &str| told.lock().unwrap().push(session.to_owned());
    let change = std::future::ready(());
    let mut sign_in = Box::pin(rig.pool.change_login(profile(1), &stopper, waiting, change));
    sign_in_waits(&rig, sign_in.as_mut()).await;
    assert!(rig.boot.is_live());
    *rig.boot.known_to_program.lock().unwrap() = None;
    rig.clock.advance(Duration::from_millis(500)).unwrap();
    sign_in.await.unwrap();
    assert!(!rig.boot.is_live());
    assert_eq!(*told.lock().unwrap(), ["terminal"]);
}
