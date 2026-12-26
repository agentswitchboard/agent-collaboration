use super::*;
use crate::{ClaudeDoorLifecycleOwner, ClaudeProfileHome, test_fixtures::manual_clock};
use std::{
    path::PathBuf,
    sync::{
        Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

const BACKOFF: Duration = Duration::from_millis(50);

fn profile(seed: u8) -> AccountProfileId {
    crate::test_fixtures::id(seed)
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
impl ClaudeWorkerDoor for Door {
    type Attachments = Vec<u32>;
    fn is_live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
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
impl ClaudeManagedAccounts for Accounts {
    type Pending = (AccountProfileId, Load);
    type Guard = Load;
    fn select_for_create<'a>(
        &'a self,
        _: Option<&'a str>,
    ) -> ClaudePoolFuture<'a, (AccountProfileId, Self::Pending)> {
        let id = *self.next.lock().unwrap();
        Box::pin(std::future::ready(Ok((id, (id, Load::new(&self.load))))))
    }
    fn pin_created<'a>(
        &'a self,
        session: &'a SessionRef,
        epoch: DoorEpoch,
        (id, load): Self::Pending,
    ) -> ClaudePoolFuture<'a, Load> {
        self.pins.lock().unwrap().insert(session.clone(), id);
        let attached =
            self.lifecycle
                .lock()
                .unwrap()
                .attach_pinned_session(session.clone(), id, epoch);
        Box::pin(std::future::ready(
            attached.map(|()| load).map_err(Into::into),
        ))
    }
    fn create_settled(&self, session: &SessionRef) {
        self.settled.lock().unwrap().push(session.clone());
    }
    fn acquire_pinned<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> ClaudePoolFuture<'a, (AccountProfileId, Load)> {
        let pin = self.pins.lock().unwrap().get(session).copied();
        let answer = match pin {
            Some(id) if !self.closed.lock().unwrap().contains(&id) => {
                Ok((id, Load::new(&self.load)))
            }
            Some(_) => Err(ClaudePoolError::Accounts("closed".into())),
            None => Err(ClaudePoolError::Accounts("no pin".into())),
        };
        Box::pin(std::future::ready(answer))
    }
    fn admit_dispatch<'a>(
        &'a self,
        session: &'a SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
        _model: switchboard_account_contracts::PinnedModelLimit<'static>,
    ) -> ClaudePoolFuture<'a, ()> {
        let live = self
            .lifecycle
            .lock()
            .unwrap()
            .validate_prompt_dispatch(session, id, epoch);
        Box::pin(std::future::ready(live.map_err(Into::into)))
    }
}

/// Starts doors on real lifecycle epochs, after yielding so starts can overlap.
struct Spawner {
    lifecycle: Arc<Mutex<ClaudeDoorLifecycleOwner>>,
    /// Starts asked for, finished or not.
    asked: AtomicUsize,
    started: Mutex<Vec<(AccountProfileId, Door)>>,
    discarded: AtomicUsize,
    template: Mutex<Door>,
}
impl ClaudeWorkerSpawner<Door> for Spawner {
    fn spawn_worker(
        &self,
        id: AccountProfileId,
    ) -> ClaudePoolFuture<'_, StartedClaudeWorker<Door>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let epoch = {
                let mut owner = self.lifecycle.lock().unwrap();
                owner.prepare_startup_door(&home(id))?
            };
            tokio::task::yield_now().await;
            self.lifecycle.lock().unwrap().mark_ready(id, epoch)?;
            let door = Door {
                attached: Arc::default(),
                live: Arc::new(AtomicBool::new(true)),
                ..self.template.lock().unwrap().clone()
            };
            self.started.lock().unwrap().push((id, door.clone()));
            Ok(StartedClaudeWorker { door, epoch })
        })
    }
    fn discard(&self, _: Door) {
        self.discarded.fetch_add(1, Ordering::SeqCst);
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

type Pool = ClaudeManagedPool<Door, (AccountProfileId, Load), Load>;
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
        let clock = manual_clock();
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
        Self {
            pool: Arc::new(Pool::new(
                accounts.clone(),
                lifecycle.clone(),
                profile(1),
                StartedClaudeWorker {
                    door: boot.clone(),
                    epoch: boot_epoch,
                },
            )),
            accounts,
            spawner: Arc::new(Spawner {
                lifecycle,
                asked: AtomicUsize::new(0),
                started: Mutex::default(),
                discarded: AtomicUsize::new(0),
                template: Mutex::default(),
            }),
            clock,
            boot,
            boot_epoch,
        }
    }
    fn load(&self) -> usize {
        self.accounts.load.load(Ordering::SeqCst)
    }
    fn active(&self) -> Vec<SessionRef> {
        self.accounts.lifecycle.lock().unwrap().active_sessions()
    }
    async fn create(&self, on: u8, name: &str) -> SessionRef {
        *self.accounts.next.lock().unwrap() = profile(on);
        let session = session(name);
        let (_, ticket) = self
            .pool
            .begin_create(None, self.spawner.as_ref())
            .await
            .unwrap();
        ticket.settle(&session).await.unwrap();
        session
    }
    async fn begin_load(
        &self,
        session: &SessionRef,
    ) -> Result<Option<ClaudeLoadTicket<Door, (AccountProfileId, Load), Load>>, ClaudePoolError>
    {
        self.pool.begin_load(session, self.spawner.as_ref()).await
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
    rig.pool.admit_dispatch(&one, None).await.unwrap();
    rig.pool.close_session(&one);
    assert_eq!(rig.load(), 1);
    assert_eq!(rig.active(), [two]);
    assert!(rig.pool.door_for(&one).is_none());
    assert!(matches!(
        rig.pool.admit_dispatch(&one, None).await,
        Err(ClaudePoolError::NotLoaded)
    ));
    // A create that never settles gives its reservation back.
    let unsettled = rig
        .pool
        .begin_create(None, rig.spawner.as_ref())
        .await
        .unwrap();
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
    rig.pool.admit_dispatch(&elsewhere, None).await.unwrap();

    // Inside the crash backoff the profile's worker does not restart.
    assert!(rig.begin_load(&crashed).await.is_err());
    assert_eq!(rig.load(), 1);
    rig.clock.advance(BACKOFF).unwrap();

    let failed = rig.begin_load(&crashed).await.unwrap().unwrap();
    assert_eq!(rig.load(), 2);
    assert!(rig.pool.door_for(&crashed).is_some());
    assert!(rig.pool.admit_dispatch(&crashed, None).await.is_err());
    assert!(matches!(
        rig.begin_load(&crashed).await,
        Err(ClaudePoolError::LoadInProgress)
    ));
    drop(failed);
    assert_eq!(rig.load(), 1);
    assert!(rig.pool.door_for(&crashed).is_none());

    let ticket = rig.begin_load(&crashed).await.unwrap().unwrap();
    ticket.confirm().unwrap();
    rig.pool.admit_dispatch(&crashed, None).await.unwrap();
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
        Err(ClaudePoolError::LoadAbandoned)
    ));
    assert_eq!(rig.load(), 0);
}

/// Session S is loading under ticket A, is closed, and loads again under ticket B on
/// the same running worker: whatever then happens to A, B's place is B's.
async fn reloaded_under_a_stale_ticket(
    rig: &Rig,
) -> (
    SessionRef,
    ClaudeLoadTicket<Door, (AccountProfileId, Load), Load>,
    ClaudeLoadTicket<Door, (AccountProfileId, Load), Load>,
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
    current: ClaudeLoadTicket<Door, (AccountProfileId, Load), Load>,
) {
    assert_eq!(rig.load(), 1);
    assert!(rig.pool.door_for(cold).is_some());
    assert!(matches!(
        rig.pool.admit_dispatch(cold, None).await,
        Err(ClaudePoolError::LoadInProgress)
    ));
    current.confirm().unwrap();
    rig.pool.admit_dispatch(cold, None).await.unwrap();
    assert_eq!(rig.load(), 1);
}

#[tokio::test]
async fn confirming_a_stale_load_does_not_open_its_successor() {
    let rig = Rig::new();
    let (cold, stale, current) = reloaded_under_a_stale_ticket(&rig).await;
    assert!(matches!(
        stale.confirm(),
        Err(ClaudePoolError::LoadAbandoned)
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
    let mut first = Box::pin(rig.pool.begin_create(None, rig.spawner.as_ref()));
    let mut second = Box::pin(rig.pool.begin_create(None, rig.spawner.as_ref()));
    assert!(futures_poll(first.as_mut()).is_pending());
    assert!(futures_poll(second.as_mut()).is_pending());
    assert_eq!(rig.spawner.asked.load(Ordering::SeqCst), 1);
    assert_eq!(rig.load(), 2);
    rig.pool.close();
    for start in [first, second] {
        assert!(matches!(
            start.await.map(|_| ()),
            Err(ClaudePoolError::ShuttingDown)
        ));
    }
    assert_eq!(rig.spawner.asked.load(Ordering::SeqCst), 1);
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
    let (one, two) = tokio::join!(
        rig.pool.begin_create(None, rig.spawner.as_ref()),
        rig.pool.begin_create(None, rig.spawner.as_ref()),
    );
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
    let mut starting = Box::pin(rig.pool.begin_create(None, rig.spawner.as_ref()));
    assert!(futures_poll(starting.as_mut()).is_pending());
    let doors = rig.pool.close();
    assert_eq!(doors.len(), 2);
    assert!(matches!(
        starting.await.map(|_| ()),
        Err(ClaudePoolError::ShuttingDown)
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
    let (_, ticket) = rig
        .pool
        .begin_create(None, rig.spawner.as_ref())
        .await
        .unwrap();
    // The worker went while the session was created, so the pin finds no place.
    rig.pool.on_worker_exited(profile(1), rig.boot_epoch);
    assert!(ticket.settle(&refused).await.is_err());

    let closed = session("closed");
    let rig_two = Rig::new();
    let (_, ticket) = rig_two
        .pool
        .begin_create(None, rig_two.spawner.as_ref())
        .await
        .unwrap();
    ticket.abandon(&closed);

    assert_eq!(*rig.accounts.settled.lock().unwrap(), [placed, refused]);
    assert_eq!(*rig_two.accounts.settled.lock().unwrap(), [closed]);
    assert_eq!(rig_two.load(), 0);
}
