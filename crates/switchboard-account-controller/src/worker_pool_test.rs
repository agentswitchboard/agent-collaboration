use super::*;
use claude_account_adapter::{ClaudeDoorLifecycleOwner, ClaudeLifecycleFences, ClaudeProfileHome};
use std::{
    path::PathBuf,
    sync::{
        Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

const BACKOFF: Duration = PAUSE_AFTER_EXIT;

fn profile(seed: u8) -> AccountProfileId {
    AccountProfileId::new_v7(1, [seed; 10])
}
fn session(name: &str) -> SessionRef {
    SessionRef {
        machine_id: String::from(profile(9)).parse().unwrap(),
        session_id: name.parse().unwrap(),
    }
}

/// A fake process: attached observers, and a hook run while they are applied.
#[derive(Clone, Default)]
struct Door {
    live: Arc<AtomicBool>,
    attached: Arc<Mutex<Vec<u32>>>,
    /// The session with work on this worker.
    busy: Arc<Mutex<Option<String>>>,
    while_attaching: Option<Arc<dyn Fn() + Send + Sync>>,
}
impl Door {
    fn running() -> Self {
        Self {
            live: Arc::new(AtomicBool::new(true)),
            ..Self::default()
        }
    }
    fn kill(&self) {
        self.live.store(false, Ordering::SeqCst);
    }
    fn attached(&self) -> Vec<u32> {
        self.attached.lock().unwrap().clone()
    }
}
impl WorkerDoor for Door {
    type Attachments = Vec<u32>;
    fn is_live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }
    fn busy_session(&self) -> Option<String> {
        self.busy.lock().unwrap().clone()
    }
    fn apply_attachments(&self, attachments: &Vec<u32>) {
        if let Some(hook) = &self.while_attaching {
            hook();
        }
        let mut attached = self.attached.lock().unwrap();
        let known = attached.len();
        attached.extend(attachments.iter().skip(known));
    }
}

/// One session's or selection's load, counted while it is held.
struct Load(Arc<AtomicUsize>);
impl Load {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count.clone())
    }
}
impl Drop for Load {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The controller over fixed pins: selects `next`, and refuses closed profiles.
struct Accounts {
    lifecycle: Arc<Mutex<ClaudeDoorLifecycleOwner>>,
    next: Mutex<AccountProfileId>,
    pins: Mutex<BTreeMap<SessionRef, AccountProfileId>>,
    closed: Mutex<Vec<AccountProfileId>>,
    load: Arc<AtomicUsize>,
    settled: Mutex<Vec<SessionRef>>,
}
impl ManagedAccounts for Accounts {
    type Pending = (AccountProfileId, Load);
    type Guard = Load;
    fn select_for_create<'a>(
        &'a self,
        _: Option<&'a str>,
    ) -> WorkerPoolFuture<'a, (AccountProfileId, Self::Pending)> {
        let id = *self.next.lock().unwrap();
        Box::pin(std::future::ready(Ok((id, (id, Load::new(&self.load))))))
    }
    fn pin_created<'a>(
        &'a self,
        session: &'a SessionRef,
        (id, load): Self::Pending,
    ) -> WorkerPoolFuture<'a, Load> {
        self.pins.lock().unwrap().insert(session.clone(), id);
        Box::pin(std::future::ready(Ok(load)))
    }
    fn create_settled(&self, session: &SessionRef) {
        self.settled.lock().unwrap().push(session.clone());
    }
    fn acquire_pinned<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> WorkerPoolFuture<'a, (AccountProfileId, Load)> {
        let pin = self.pins.lock().unwrap().get(session).copied();
        let answer = match pin {
            Some(id) if !self.closed.lock().unwrap().contains(&id) => {
                Ok((id, Load::new(&self.load)))
            }
            Some(_) => Err(WorkerPoolError::Accounts("closed".into())),
            None => Err(WorkerPoolError::Accounts("no pin".into())),
        };
        Box::pin(std::future::ready(answer))
    }
    fn admit_dispatch<'a>(
        &'a self,
        session: &'a SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
        _model: switchboard_account_contracts::PinnedModelLimit<'static>,
    ) -> WorkerPoolFuture<'a, ()> {
        let live = self
            .lifecycle
            .lock()
            .unwrap()
            .validate_prompt_dispatch(session, id, epoch);
        Box::pin(std::future::ready(live.map_err(refused)))
    }
}

/// Starts doors on real lifecycle epochs, after yielding so starts can overlap.
struct Spawner {
    lifecycle: Arc<Mutex<ClaudeDoorLifecycleOwner>>,
    /// Starts asked for, finished or not.
    asked: watch::Sender<usize>,
    started: Mutex<Vec<(AccountProfileId, Door)>>,
    discarded: AtomicUsize,
    template: Mutex<Door>,
    /// What the next starts do. Empty: they succeed.
    plan: Mutex<std::collections::VecDeque<Plan>>,
}
enum Plan {
    Fails(&'static str),
    Refuses,
    StartsWhen(Arc<tokio::sync::Notify>),
}
impl WorkerSpawner<Door> for Spawner {
    fn spawn_worker(&self, id: AccountProfileId) -> SpawnFuture<'_, Door> {
        self.asked.send_modify(|asked| *asked += 1);
        Box::pin(async move {
            let planned = self.plan.lock().unwrap().pop_front();
            match planned {
                Some(Plan::Fails(reason)) => {
                    return Err(StartAttemptError::Failed(reason.to_owned()));
                }
                Some(Plan::Refuses) => {
                    let refusal = WorkerPoolError::Accounts("sign in again".to_owned());
                    return Err(StartAttemptError::Refused(refusal));
                }
                Some(Plan::StartsWhen(released)) => released.notified().await,
                None => {}
            }
            let refused = |error| StartAttemptError::Refused(refused(error));
            let epoch = {
                let mut owner = self.lifecycle.lock().unwrap();
                owner.prepare_startup_door(&home(id)).map_err(refused)?
            };
            tokio::task::yield_now().await;
            self.lifecycle
                .lock()
                .unwrap()
                .mark_ready(id, epoch)
                .map_err(refused)?;
            let door = Door {
                attached: Arc::default(),
                busy: Arc::default(),
                live: Arc::new(AtomicBool::new(true)),
                ..self.template.lock().unwrap().clone()
            };
            self.started.lock().unwrap().push((id, door.clone()));
            Ok(StartedWorker { door, epoch })
        })
    }
    fn discard(&self, _: Door) {
        self.discarded.fetch_add(1, Ordering::SeqCst);
    }
}
fn refused(error: claude_account_adapter::ClaudeAdapterError) -> WorkerPoolError {
    WorkerPoolError::Accounts(error.to_string())
}
impl Spawner {
    fn plans(&self, next: impl IntoIterator<Item = Plan>) {
        self.plan.lock().unwrap().extend(next);
    }
    async fn asked_at_least(&self, starts: usize) {
        let mut asked = self.asked.subscribe();
        asked.wait_for(|asked| *asked >= starts).await.unwrap();
    }
}
fn home(id: AccountProfileId) -> ClaudeProfileHome {
    let config_dir = PathBuf::from("/state/accounts/claude")
        .join(String::from(id))
        .join("config");
    ClaudeProfileHome {
        profile_id: id,
        skill_roots: Vec::new(),
        config_dir,
    }
}

type Create = CreateTicket<Door, (AccountProfileId, Load), Load>;
type Pool = ManagedWorkerPool<Door, (AccountProfileId, Load), Load>;
struct Rig {
    pool: Arc<Pool>,
    accounts: Arc<Accounts>,
    spawner: Arc<Spawner>,
    clock: Arc<router_clock::ManualClock>,
    boot: Door,
    boot_epoch: DoorEpoch,
}
impl Rig {
    /// A pool whose boot worker runs under profile 1.
    fn new() -> Self {
        let clock = Arc::new(router_clock::ManualClock::new(
            "2026-12-23T12:00:00Z".parse().unwrap(),
        ));
        let mut owner = ClaudeDoorLifecycleOwner::new(clock.clone(), BACKOFF);
        let boot_epoch = owner.start_door(&home(profile(1))).unwrap();
        owner.mark_ready(profile(1), boot_epoch).unwrap();
        let lifecycle = Arc::new(Mutex::new(owner));
        let accounts = Arc::new(Accounts {
            lifecycle: lifecycle.clone(),
            next: Mutex::new(profile(1)),
            pins: Mutex::default(),
            closed: Mutex::default(),
            load: Arc::default(),
            settled: Mutex::default(),
        });
        let boot = Door::running();
        let pool = Arc::new(Pool::new(
            AccountHarnessKind::Claude,
            clock.clone(),
            accounts.clone(),
            Arc::new(ClaudeLifecycleFences(lifecycle.clone())),
        ));
        pool.adopt_started(
            profile(1),
            StartedWorker {
                door: boot.clone(),
                epoch: boot_epoch,
            },
        );
        Self {
            pool,
            accounts,
            spawner: Arc::new(Spawner {
                lifecycle,
                asked: watch::Sender::new(0),
                started: Mutex::default(),
                discarded: AtomicUsize::new(0),
                template: Mutex::default(),
                plan: Mutex::default(),
            }),
            clock,
            boot,
            boot_epoch,
        }
    }
    fn load(&self) -> usize {
        self.accounts.load.load(Ordering::SeqCst)
    }
    /// Wait until the running start pauses for `delay` before its next attempt.
    async fn start_pauses_for(&self, delay: Duration) {
        let until = self.clock.monotonic_now() + delay;
        self.clock.not_due_check_now(until).await;
    }
    fn active(&self) -> Vec<SessionRef> {
        self.accounts.lifecycle.lock().unwrap().active_sessions()
    }
    async fn create(&self, on: u8, name: &str) -> SessionRef {
        *self.accounts.next.lock().unwrap() = profile(on);
        let session = session(name);
        let (_, ticket) = self.begin_create().await.unwrap();
        ticket.settle(&session).await.unwrap();
        session
    }
    async fn begin_create(&self) -> Result<(Door, Create), WorkerPoolError> {
        let chosen = self.pool.begin_create(None, self.spawner.clone()).await?;
        chosen.on_worker().await
    }
    async fn begin_load(
        &self,
        session: &SessionRef,
    ) -> Result<Option<LoadTicket<Door, (AccountProfileId, Load), Load>>, WorkerPoolError> {
        self.pool.begin_load(session, self.spawner.clone()).await
    }
}

#[tokio::test]
async fn a_created_session_holds_its_load_until_it_closes_and_leaves_the_active_set() {
    let rig = Rig::new();
    let one = rig.create(1, "one").await;
    let two = rig.create(2, "two").await;
    assert_eq!(rig.load(), 2);
    assert_eq!(rig.active(), [one.clone(), two.clone()]);
    assert!(Arc::ptr_eq(
        &rig.pool.door_for(&one).unwrap().live,
        &rig.boot.live
    ));
    assert!(!Arc::ptr_eq(
        &rig.pool.door_for(&two).unwrap().live,
        &rig.boot.live
    ));
    rig.pool
        .admit_dispatch(&one, PinnedModelLimit::AnyBucket)
        .await
        .unwrap();
    rig.pool.close_session(&one);
    assert_eq!(rig.load(), 1);
    assert_eq!(rig.active(), [two]);
    assert!(rig.pool.door_for(&one).is_none());
    assert!(matches!(
        rig.pool
            .admit_dispatch(&one, PinnedModelLimit::AnyBucket)
            .await,
        Err(WorkerPoolError::NotLoaded(_))
    ));
    // A create that never settles gives its reservation back.
    let unsettled = rig.begin_create().await.unwrap();
    assert_eq!(rig.load(), 2);
    drop(unsettled);
    assert_eq!(rig.load(), 1);
}

#[tokio::test]
async fn a_crash_releases_its_sessions_and_only_a_confirmed_load_brings_one_back() {
    let rig = Rig::new();
    let crashed = rig.create(1, "crashed").await;
    let elsewhere = rig.create(2, "elsewhere").await;
    rig.boot.kill();
    assert!(rig.pool.door_for(&crashed).is_none());
    let stopped = rig
        .pool
        .on_worker_exited(profile(1), rig.boot_epoch)
        .unwrap();
    assert!(Arc::ptr_eq(&stopped.live, &rig.boot.live));
    assert!(
        rig.pool
            .on_worker_exited(profile(1), rig.boot_epoch)
            .is_none()
    );
    assert_eq!(rig.load(), 1);
    assert_eq!(rig.active(), std::slice::from_ref(&elsewhere));
    assert!(rig.pool.is_open());
    rig.pool
        .admit_dispatch(&elsewhere, PinnedModelLimit::AnyBucket)
        .await
        .unwrap();

    // Inside the crash backoff the profile's worker does not restart: the load waits.
    let mut waiting = Box::pin(rig.begin_load(&crashed));
    assert!(futures_poll(waiting.as_mut()).is_pending());
    rig.start_pauses_for(PAUSE_AFTER_EXIT).await;
    assert!(futures_poll(waiting.as_mut()).is_pending());
    assert_eq!(*rig.spawner.asked.borrow(), 1);
    rig.clock.advance(PAUSE_AFTER_EXIT).unwrap();
    let failed = waiting.await.unwrap().unwrap();
    assert_eq!(rig.load(), 2);
    assert!(rig.pool.door_for(&crashed).is_some());
    assert!(
        rig.pool
            .admit_dispatch(&crashed, PinnedModelLimit::AnyBucket)
            .await
            .is_err()
    );
    assert!(matches!(
        rig.begin_load(&crashed).await,
        Err(WorkerPoolError::LoadInProgress(_))
    ));
    drop(failed);
    assert_eq!(rig.load(), 1);
    assert!(rig.pool.door_for(&crashed).is_none());

    let ticket = rig.begin_load(&crashed).await.unwrap().unwrap();
    ticket.confirm().unwrap();
    rig.pool
        .admit_dispatch(&crashed, PinnedModelLimit::AnyBucket)
        .await
        .unwrap();
    assert_eq!(rig.load(), 2);
    assert!(rig.begin_load(&crashed).await.unwrap().is_none());
    let starts = rig.spawner.started.lock().unwrap();
    let again = starts.iter().filter(|(id, _)| *id == profile(1)).count();
    assert_eq!(again, 1, "one fresh worker for the crashed profile");
}

/// A worker that dies while a session is loading takes the load with it.
#[tokio::test]
async fn a_load_whose_worker_exits_cannot_be_confirmed() {
    let rig = Rig::new();
    let cold = session("cold");
    rig.accounts
        .pins
        .lock()
        .unwrap()
        .insert(cold.clone(), profile(1));
    let ticket = rig.begin_load(&cold).await.unwrap().unwrap();
    rig.boot.kill();
    rig.pool.on_worker_exited(profile(1), rig.boot_epoch);
    assert_eq!(rig.load(), 0);
    assert!(matches!(
        ticket.confirm(),
        Err(WorkerPoolError::LoadAbandoned(_))
    ));
    assert_eq!(rig.load(), 0);
}

/// Session S is loading under ticket A, is closed, and loads again under ticket B on
/// the same running worker: whatever then happens to A, B's place is B's.
async fn reloaded_under_a_stale_ticket(
    rig: &Rig,
) -> (
    SessionRef,
    LoadTicket<Door, (AccountProfileId, Load), Load>,
    LoadTicket<Door, (AccountProfileId, Load), Load>,
) {
    let cold = session("cold");
    rig.accounts
        .pins
        .lock()
        .unwrap()
        .insert(cold.clone(), profile(1));
    let stale = rig.begin_load(&cold).await.unwrap().unwrap();
    rig.pool.close_session(&cold);
    assert_eq!(rig.load(), 0);
    let current = rig.begin_load(&cold).await.unwrap().unwrap();
    assert_eq!(
        (stale.profile, stale.epoch),
        (current.profile, current.epoch)
    );
    assert_eq!(rig.load(), 1);
    (cold, stale, current)
}

/// The load still waits for its own ticket, which then opens the session.
async fn only_its_own_ticket_opens(
    rig: &Rig,
    cold: &SessionRef,
    current: LoadTicket<Door, (AccountProfileId, Load), Load>,
) {
    assert_eq!(rig.load(), 1);
    assert!(rig.pool.door_for(cold).is_some());
    assert!(matches!(
        rig.pool
            .admit_dispatch(cold, PinnedModelLimit::AnyBucket)
            .await,
        Err(WorkerPoolError::LoadInProgress(_))
    ));
    current.confirm().unwrap();
    rig.pool
        .admit_dispatch(cold, PinnedModelLimit::AnyBucket)
        .await
        .unwrap();
    assert_eq!(rig.load(), 1);
}

#[tokio::test]
async fn confirming_a_stale_load_does_not_open_its_successor() {
    let rig = Rig::new();
    let (cold, stale, current) = reloaded_under_a_stale_ticket(&rig).await;
    assert!(matches!(
        stale.confirm(),
        Err(WorkerPoolError::LoadAbandoned(_))
    ));
    only_its_own_ticket_opens(&rig, &cold, current).await;
}

#[tokio::test]
async fn dropping_a_stale_load_does_not_take_its_successors_place() {
    let rig = Rig::new();
    let (cold, stale, current) = reloaded_under_a_stale_ticket(&rig).await;
    drop(stale);
    only_its_own_ticket_opens(&rig, &cold, current).await;
}

/// Two creates need the same absent worker. The pool closes while the first is mid
/// launch and the second waits for it: the second never launches anything.
#[tokio::test]
async fn a_start_that_waited_through_the_close_launches_nothing() {
    let rig = Rig::new();
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut first = Box::pin(rig.begin_create());
    let mut second = Box::pin(rig.begin_create());
    assert!(futures_poll(first.as_mut()).is_pending());
    assert!(futures_poll(second.as_mut()).is_pending());
    rig.spawner.asked_at_least(1).await;
    assert_eq!(*rig.spawner.asked.borrow(), 1);
    assert_eq!(rig.load(), 2);
    rig.pool.close();
    for start in [first, second] {
        assert!(matches!(
            start.await.map(|_| ()),
            Err(WorkerPoolError::ShuttingDown(_))
        ));
    }
    assert_eq!(*rig.spawner.asked.borrow(), 1);
    assert_eq!(rig.spawner.discarded.load(Ordering::SeqCst), 1);
    assert_eq!(rig.load(), 0);
}

#[tokio::test]
async fn a_closed_profile_never_gets_a_worker_for_its_pinned_session() {
    let rig = Rig::new();
    let pinned = session("pinned");
    rig.accounts
        .pins
        .lock()
        .unwrap()
        .insert(pinned.clone(), profile(2));
    rig.accounts.closed.lock().unwrap().push(profile(2));
    assert!(rig.begin_load(&pinned).await.is_err());
    assert!(rig.begin_load(&session("unpinned")).await.is_err());
    assert!(rig.spawner.started.lock().unwrap().is_empty());
    assert_eq!(rig.load(), 0);
}

#[tokio::test]
async fn overlapping_creates_on_one_profile_share_one_worker() {
    let rig = Rig::new();
    *rig.accounts.next.lock().unwrap() = profile(2);
    let (one, two) = tokio::join!(rig.begin_create(), rig.begin_create(),);
    let ((one, _first), (two, _second)) = (one.unwrap(), two.unwrap());
    assert!(Arc::ptr_eq(&one.live, &two.live));
    assert_eq!(rig.spawner.started.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_closed_pool_starts_nothing_and_releases_every_session_as_its_workers_exit() {
    let rig = Rig::new();
    rig.create(1, "one").await;
    rig.create(2, "two").await;
    // This start is in flight when the pool closes: its worker is handed back.
    *rig.accounts.next.lock().unwrap() = profile(3);
    let mut starting = Box::pin(rig.begin_create());
    assert!(futures_poll(starting.as_mut()).is_pending());
    rig.spawner.asked_at_least(2).await;
    let doors = rig.pool.close();
    assert_eq!(doors.len(), 2);
    assert!(matches!(
        starting.await.map(|_| ()),
        Err(WorkerPoolError::ShuttingDown(_))
    ));
    assert_eq!(rig.spawner.discarded.load(Ordering::SeqCst), 1);
    assert!(!rig.pool.is_open());
    assert_eq!(rig.load(), 2);
    let second = rig
        .accounts
        .lifecycle
        .lock()
        .unwrap()
        .door_state(profile(2))
        .unwrap()
        .current_epoch();
    rig.pool.on_worker_exited(profile(1), rig.boot_epoch);
    rig.pool.on_worker_exited(profile(2), second);
    assert_eq!(rig.load(), 0);
    assert!(rig.active().is_empty());
}

fn futures_poll<F: Future>(future: Pin<&mut F>) -> std::task::Poll<F::Output> {
    future.poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
}

/// A worker gets its attachments under the very lock that publishes it, so no
/// attachment can be recorded between the two and miss it.
#[tokio::test]
async fn a_worker_is_attached_inside_the_lock_that_publishes_it() {
    let rig = Rig::new();
    let locked = Arc::new(AtomicBool::new(false));
    let (pool, saw) = (Arc::downgrade(&rig.pool), locked.clone());
    rig.spawner.template.lock().unwrap().while_attaching = Some(Arc::new(move || {
        let pool = pool.upgrade().unwrap();
        saw.store(pool.state.try_lock().is_err(), Ordering::SeqCst);
    }));
    rig.pool
        .install_attachment(|attachments| attachments.push(1));
    rig.create(2, "two").await;
    assert!(locked.load(Ordering::SeqCst));
    rig.pool
        .install_attachment(|attachments| attachments.push(2));
    let started = rig.spawner.started.lock().unwrap();
    assert_eq!(started[0].1.attached(), [1, 2]);
    assert_eq!(rig.boot.attached(), [1, 2]);
}

/// The same promise with real threads: whichever side wins, every worker ends up
/// with every attachment, once, in order.
#[test]
fn attachments_racing_worker_starts_reach_every_worker() {
    for _ in 0..200 {
        let rig = Arc::new(Rig::new());
        let gate = Arc::new(Barrier::new(2));
        let starting = {
            let (rig, gate) = (rig.clone(), gate.clone());
            std::thread::spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap()
                    .block_on(async {
                        gate.wait();
                        rig.create(2, "two").await;
                    });
            })
        };
        gate.wait();
        for attachment in 0..4 {
            rig.pool.install_attachment(|all| all.push(attachment));
        }
        starting.join().unwrap();
        let started = rig.spawner.started.lock().unwrap();
        assert_eq!(started[0].1.attached(), [0, 1, 2, 3]);
    }
}

#[tokio::test]
async fn every_create_that_named_a_session_says_when_it_is_over() {
    let rig = Rig::new();
    let placed = rig.create(1, "placed").await;

    let refused = session("refused");
    let (_, ticket) = rig.begin_create().await.unwrap();
    // The worker went while the session was created, so the pin finds no place.
    rig.pool.on_worker_exited(profile(1), rig.boot_epoch);
    assert!(ticket.settle(&refused).await.is_err());

    let closed = session("closed");
    let rig_two = Rig::new();
    let (_, ticket) = rig_two.begin_create().await.unwrap();
    // The create failed after the agent named its session.
    ticket
        .placement()
        .upgrade()
        .unwrap()
        .place(&closed)
        .unwrap();
    assert!(rig_two.pool.door_for(&closed).is_some());
    drop(ticket);
    assert!(rig_two.pool.door_for(&closed).is_none());
    assert!(rig_two.active().is_empty());

    assert_eq!(*rig.accounts.settled.lock().unwrap(), [placed, refused]);
    assert_eq!(*rig_two.accounts.settled.lock().unwrap(), [closed]);
    assert_eq!(rig_two.load(), 0);
}

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[tokio::test]
async fn an_empty_pool_starts_a_worker_when_a_session_or_a_check_needs_one() {
    let rig = Rig::new();
    rig.pool.on_worker_exited(profile(1), rig.boot_epoch);
    assert!(rig.pool.is_open());
    assert!(rig.pool.live_doors().is_empty());
    let checked = rig
        .pool
        .running_worker(profile(2), rig.spawner.clone())
        .await
        .unwrap();
    rig.create(2, "one").await;
    assert_eq!(rig.pool.live_doors().len(), 1);
    assert!(Arc::ptr_eq(&rig.pool.live_doors()[0].live, &checked.live));
    assert_eq!(*rig.spawner.asked.borrow(), 1);
}

/// The account is known before its worker runs, so choosing never waits for a start.
#[tokio::test]
async fn a_create_knows_its_account_before_the_worker_runs() {
    let rig = Rig::new();
    let released = Arc::new(tokio::sync::Notify::new());
    rig.spawner.plans([Plan::StartsWhen(released.clone())]);
    *rig.accounts.next.lock().unwrap() = profile(2);
    let chosen = rig
        .pool
        .begin_create(None, rig.spawner.clone())
        .await
        .unwrap();
    assert_eq!(chosen.profile(), profile(2));
    assert_eq!(*rig.spawner.asked.borrow(), 0);
    let mut starting = Box::pin(chosen.on_worker());
    assert!(futures_poll(starting.as_mut()).is_pending());
    released.notify_one();
    starting.await.unwrap();
}

/// A worker that needs a day is slow, not broken: one start, no second program, and the
/// create that waited gets it.
#[tokio::test]
async fn a_start_that_needs_a_day_is_waited_for() {
    let rig = Rig::new();
    let released = Arc::new(tokio::sync::Notify::new());
    rig.spawner.plans([Plan::StartsWhen(released.clone())]);
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut create = Box::pin(rig.begin_create());
    assert!(futures_poll(create.as_mut()).is_pending());
    rig.spawner.asked_at_least(1).await;
    rig.clock.advance(DAY).unwrap();
    assert!(futures_poll(create.as_mut()).is_pending());
    released.notify_one();
    create.await.unwrap();
    assert_eq!(*rig.spawner.asked.borrow(), 1);
}

/// Giving up ends the wait at once. The start goes on, and the next caller joins it.
#[tokio::test]
async fn a_caller_that_gives_up_leaves_the_start_to_the_next_one() {
    let rig = Rig::new();
    let released = Arc::new(tokio::sync::Notify::new());
    rig.spawner.plans([Plan::StartsWhen(released.clone())]);
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut given_up = Box::pin(rig.begin_create());
    assert!(futures_poll(given_up.as_mut()).is_pending());
    rig.spawner.asked_at_least(1).await;
    assert_eq!(rig.load(), 1);
    drop(given_up);
    assert_eq!(rig.load(), 0, "the reservation is released at once");
    let mut next = Box::pin(rig.begin_create());
    assert!(futures_poll(next.as_mut()).is_pending());
    released.notify_one();
    next.await.unwrap();
    assert_eq!(*rig.spawner.asked.borrow(), 1);
}

#[tokio::test]
async fn a_worker_that_fails_four_times_and_then_starts_serves_the_waiting_create() {
    let rig = Rig::new();
    rig.spawner
        .plans([1, 2, 3, 4].map(|_| Plan::Fails("no such model")));
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut create = Box::pin(rig.begin_create());
    assert!(futures_poll(create.as_mut()).is_pending());
    for seconds in [1, 2, 4, 8] {
        rig.start_pauses_for(Duration::from_secs(seconds)).await;
        assert!(futures_poll(create.as_mut()).is_pending());
        rig.clock.advance(Duration::from_secs(seconds)).unwrap();
    }
    create.await.unwrap();
    assert_eq!(*rig.spawner.asked.borrow(), 5);
}

/// The fifth failure answers everyone who waits with the program's own reason. The next
/// call tries again, and nothing tries by itself.
#[tokio::test]
async fn five_failed_starts_answer_with_the_programs_reason() {
    let rig = Rig::new();
    rig.spawner
        .plans([1, 2, 3, 4, 5].map(|_| Plan::Fails("no such model")));
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut first = Box::pin(rig.begin_create());
    let mut second = Box::pin(rig.begin_create());
    assert!(futures_poll(first.as_mut()).is_pending());
    assert!(futures_poll(second.as_mut()).is_pending());
    for seconds in [1, 2, 4, 8] {
        rig.start_pauses_for(Duration::from_secs(seconds)).await;
        rig.clock.advance(Duration::from_secs(seconds)).unwrap();
    }
    for create in [first, second] {
        let message = create.await.err().unwrap().to_string();
        assert!(
            message.contains("Claude could not start: no such model"),
            "{message}"
        );
        assert!(message.contains("try again"), "{message}");
    }
    assert_eq!(rig.load(), 0);
    rig.clock.advance(DAY).unwrap();
    assert_eq!(*rig.spawner.asked.borrow(), 5);
    rig.begin_create().await.unwrap();
    assert_eq!(*rig.spawner.asked.borrow(), 6);
}

/// An account that needs a sign-in, or a missing program, is not tried five times.
#[tokio::test]
async fn a_refused_start_answers_at_once() {
    let rig = Rig::new();
    rig.spawner.plans([Plan::Refuses]);
    *rig.accounts.next.lock().unwrap() = profile(2);
    let message = rig.begin_create().await.err().unwrap().to_string();
    assert_eq!(message, "sign in again");
    assert_eq!(*rig.spawner.asked.borrow(), 1);
}

/// Closing ends the pause between two starts, and `finish_starts` waits for that end.
#[tokio::test]
async fn closing_the_pool_ends_a_pause_between_starts() {
    let rig = Rig::new();
    rig.spawner.plans([Plan::Fails("no such model")]);
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut create = Box::pin(rig.begin_create());
    assert!(futures_poll(create.as_mut()).is_pending());
    rig.start_pauses_for(Duration::from_secs(1)).await;
    rig.pool.close();
    rig.pool.finish_starts().await;
    assert!(matches!(
        create.await.map(|_| ()),
        Err(WorkerPoolError::ShuttingDown(_))
    ));
    assert_eq!(*rig.spawner.asked.borrow(), 1);
}

/// From the moment the agent names a session until its create settles, it has a place on
/// its worker and takes no prompt: a message in between starts no second load.
#[tokio::test]
async fn a_created_session_is_placed_before_it_settles() {
    let rig = Rig::new();
    let named = session("named");
    let (_, ticket) = rig.begin_create().await.unwrap();
    ticket.placement().upgrade().unwrap().place(&named).unwrap();
    assert!(rig.pool.door_for(&named).is_some());
    assert!(matches!(
        rig.pool
            .admit_dispatch(&named, PinnedModelLimit::AnyBucket)
            .await,
        Err(WorkerPoolError::LoadInProgress(_))
    ));
    assert!(matches!(
        rig.begin_load(&named).await,
        Err(WorkerPoolError::LoadInProgress(_))
    ));
    assert!(rig.accounts.settled.lock().unwrap().is_empty());
    ticket.settle(&named).await.unwrap();
    rig.pool
        .admit_dispatch(&named, PinnedModelLimit::AnyBucket)
        .await
        .unwrap();
    assert_eq!(rig.load(), 1);
    assert_eq!(*rig.accounts.settled.lock().unwrap(), [named]);
}

/// Stops doors, and counts the signals each got.
#[derive(Default)]
struct Stopper(Mutex<Vec<Door>>);
impl WorkerStopper<Door> for Stopper {
    fn stop(&self, door: Door) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        door.kill();
        self.0.lock().unwrap().push(door);
        Box::pin(std::future::ready(()))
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
    assert_eq!(stopper.0.lock().unwrap().len(), 1);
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
    assert!(stopper.0.lock().unwrap().is_empty());
}
