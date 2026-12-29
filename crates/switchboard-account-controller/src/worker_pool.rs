//! One managed endpoint of a harness: a worker per profile, every session on its own
//! pinned profile's worker, and the active load each of those sessions holds.
//!
//! Workers, sessions and attachments change under one lock, with the lifecycle's
//! fences taken inside it. So a worker is published and given its attachments at
//! once, and a worker's exit takes its epoch, its sessions and their load together.
//!
//! A pool starts empty. It asks a spawner for a worker when a session needs one, in a
//! task of its own, one per account: a caller that gives up leaves the start running
//! and the next caller joins it. A start has no time limit. One that fails is tried
//! again by the rule in `worker_start_retries`.
use crate::worker_start_retries::{PAUSE_AFTER_EXIT, StartAttemptError};
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    collections::{BTreeMap, BTreeSet},
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, DoorEpoch, PinnedModelLimit, SessionFenceError,
    SessionLoadFences,
};
use tokio::sync::watch;
use workspace_ids::SessionRef;

/// Every refusal names the harness, because the agent that reads it asked for a session
/// and not for a pool.
#[derive(Debug, Clone, thiserror::Error)]
pub enum WorkerPoolError {
    #[error("the {} account's worker {}", .0.display_name(), .1)]
    Fence(AccountHarnessKind, SessionFenceError),
    /// The account controller's own refusal.
    #[error("{0}")]
    Accounts(String),
    #[error("this {} session is not loaded on its account's worker; send it a prompt to load it", .0.display_name())]
    NotLoaded(AccountHarnessKind),
    #[error("this {} session is already being loaded", .0.display_name())]
    LoadInProgress(AccountHarnessKind),
    #[error("the {} account's worker exited; send it a prompt to load it again", .0.display_name())]
    WorkerExited(AccountHarnessKind),
    #[error("this load of the {} session was abandoned; send it a prompt to load it again", .0.display_name())]
    LoadAbandoned(AccountHarnessKind),
    #[error("the {} endpoint is shutting down", .0.display_name())]
    ShuttingDown(AccountHarnessKind),
    #[error("this {} account is signing in; send it again in a moment", .0.display_name())]
    SigningIn(AccountHarnessKind),
    /// The program failed to start, five times in a row.
    #[error(
        "{} could not start: {reason}. Check the {} program and the account, then try again.",
        .harness.display_name(),
        .harness.display_name()
    )]
    StartFailed {
        harness: AccountHarnessKind,
        reason: String,
    },
}

pub type WorkerPoolFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, WorkerPoolError>> + Send + 'a>>;

/// The account controller as the pool uses it, acting for the endpoint's owner.
pub trait ManagedAccounts: Send + Sync {
    /// A selection not settled yet. Dropping it releases its reserved load.
    type Pending: Send;
    /// A live session's active load. Dropping it releases that load.
    type Guard: Send;
    /// The profile a new session runs under, for the requested model.
    fn select_for_create<'a>(
        &'a self,
        model: Option<&'a str>,
    ) -> WorkerPoolFuture<'a, (AccountProfileId, Self::Pending)>;
    /// Durably pin a session just created on the selected profile's worker. The pool
    /// has already placed it there.
    fn pin_created<'a>(
        &'a self,
        session: &'a SessionRef,
        pending: Self::Pending,
    ) -> WorkerPoolFuture<'a, Self::Guard>;
    /// The create that named this session is over: its durable pin and worker placement are now
    /// both visible to observers, or it left the session without a place.
    fn create_settled(&self, _session: &SessionRef) {}
    /// The profile a session is durably pinned to, if that profile may still serve
    /// it, with the load the session will hold.
    fn acquire_pinned<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> WorkerPoolFuture<'a, (AccountProfileId, Self::Guard)>;
    /// The load of a session on the account that is already known to hold it. A session
    /// without a stored row has no pin to look up; every other check is the same.
    fn acquire_on<'a>(
        &'a self,
        session: &'a SessionRef,
        profile: AccountProfileId,
    ) -> WorkerPoolFuture<'a, Self::Guard>;
    /// Admit work for a session live on `profile`'s worker at `epoch`, without a look for its
    /// pin, for the same reason.
    fn admit_on<'a>(
        &'a self,
        session: &'a SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
        model: PinnedModelLimit<'static>,
    ) -> WorkerPoolFuture<'a, ()>;
    /// Admit work for a session live on `profile`'s worker at `epoch`.
    fn admit_dispatch<'a>(
        &'a self,
        session: &'a SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
        model: PinnedModelLimit<'static>,
    ) -> WorkerPoolFuture<'a, ()>;
}

/// `Ok` when a worker is idle.
pub type WorkAnswer<'a> = Pin<Box<dyn Future<Output = Result<(), Option<String>>> + Send + 'a>>;

/// A running worker as the pool sees it.
pub trait WorkerDoor: Clone + Send + Sync + 'static {
    /// What the endpoint attaches to every worker it has or will have.
    type Attachments: Default + Send;
    fn is_live(&self) -> bool;
    /// A session on this worker with a running turn or a queued message, if any.
    fn busy_session(&self) -> Option<String>;
    /// Work that only the program itself can tell of, such as a turn that a person began in
    /// a terminal. The error names its session, when the program answered.
    fn ask_for_work(&self) -> WorkAnswer<'_> {
        Box::pin(std::future::ready(Ok(())))
    }
    /// Bring the worker up to `attachments`. Repeating it adds only what is new.
    fn apply_attachments(&self, attachments: &Self::Attachments);
}

/// A worker started under its profile's isolated configuration and confirmed ready
/// on `epoch`.
pub struct StartedWorker<D> {
    pub door: D,
    pub epoch: DoorEpoch,
}

/// One attempt to start a worker. `Refused` ends the start; `Failed` is tried again.
pub type SpawnFuture<'a, D> = Pin<
    Box<
        dyn Future<Output = Result<StartedWorker<D>, StartAttemptError<WorkerPoolError>>>
            + Send
            + 'a,
    >,
>;

/// Starts worker processes for the pool, and reports each one's exit through
/// `ManagedWorkerPool::on_worker_exited`.
pub trait WorkerSpawner<D>: Send + Sync {
    fn spawn_worker(&self, profile: AccountProfileId) -> SpawnFuture<'_, D>;
    /// Stop a worker the pool no longer holds, and report once its program is gone.
    fn discard(&self, door: D, gone: WorkerGone);
}

/// Work the pool admitted on one account: a create, a load or a turn. The account's
/// worker is not stopped for a new login while any is held.
#[derive(Clone, Debug)]
pub struct WorkLease {
    _held: Arc<()>,
}

struct Worker<D> {
    door: D,
    epoch: DoorEpoch,
}

/// A session placed on its pinned profile's worker, with the load it holds.
struct PlacedSession<G> {
    profile: AccountProfileId,
    epoch: DoorEpoch,
    /// The load still running for it, if any: the worker may serve the session, but
    /// prompts may not reach it, and only that load's ticket settles it.
    loading: Option<u64>,
    /// Absent while a create still holds it as its reservation.
    _load: Option<G>,
}

impl<G> PlacedSession<G> {
    /// Whether the session is on this worker and takes work.
    fn is_open_on(&self, profile: AccountProfileId, epoch: DoorEpoch) -> bool {
        self.loading.is_none() && (self.profile, self.epoch) == (profile, epoch)
    }
}

/// How a load ended. A create also hands over the load it held as its reservation.
enum LoadSettled<G> {
    Loaded(Option<G>),
    NotLoaded,
}

type StartOutcome<D> = Result<(D, DoorEpoch), WorkerPoolError>;

struct PoolState<D: WorkerDoor, G> {
    workers: BTreeMap<AccountProfileId, Worker<D>>,
    sessions: BTreeMap<SessionRef, PlacedSession<G>>,
    attachments: D::Attachments,
    /// The start running for a profile, if any. There is never a second one.
    starts: BTreeMap<AccountProfileId, watch::Receiver<Option<StartOutcome<D>>>>,
    /// When the program of a profile whose worker stopped may be started again.
    restart_at: BTreeMap<AccountProfileId, ClockInstant>,
    /// One token per account, cloned into every lease on it.
    leases: BTreeMap<AccountProfileId, Arc<()>>,
    /// Accounts whose login is being changed: they take no new work.
    signing_in: BTreeSet<AccountProfileId>,
    /// How many programs of an account ended by themselves and are not gone yet. No other
    /// program starts in that folder meanwhile, and its login does not change.
    ending: BTreeMap<AccountProfileId, usize>,
    /// Numbers each load, so a ticket outliving its session's place settles nothing.
    last_load_attempt: u64,
    closed: bool,
}

impl<D: WorkerDoor, G> PoolState<D, G> {
    fn live_worker(&self, profile: AccountProfileId) -> Option<&Worker<D>> {
        self.workers
            .get(&profile)
            .filter(|worker| worker.door.is_live())
    }
    fn place_loading(
        &mut self,
        session: &SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
        load: Option<G>,
    ) -> u64 {
        self.last_load_attempt += 1;
        let attempt = self.last_load_attempt;
        self.sessions.insert(
            session.clone(),
            PlacedSession {
                profile,
                epoch,
                loading: Some(attempt),
                _load: load,
            },
        );
        attempt
    }
    fn serves(&self, profile: AccountProfileId, epoch: DoorEpoch) -> bool {
        self.live_worker(profile)
            .is_some_and(|worker| worker.epoch == epoch)
    }
}

pub struct ManagedWorkerPool<D: WorkerDoor, P: Send + 'static, G: Send + 'static> {
    harness: AccountHarnessKind,
    accounts: Arc<dyn ManagedAccounts<Pending = P, Guard = G>>,
    fences: Arc<dyn SessionLoadFences>,
    clock: Arc<dyn RuntimeClock>,
    state: Mutex<PoolState<D, G>>,
    /// Turns true once, when the pool closes, and ends every pause between starts.
    closing: watch::Sender<bool>,
    /// Changes when a start may no longer be wanted: a sign-in began, or the pool closed.
    starts_unwanted: watch::Sender<()>,
    /// Changes when a program that was ending is gone.
    program_gone: watch::Sender<()>,
    /// One change of login at a time for each account.
    sign_ins: Mutex<BTreeMap<AccountProfileId, Arc<tokio::sync::Mutex<()>>>>,
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> ManagedWorkerPool<D, P, G> {
    /// An endpoint's pool. It holds no worker yet.
    pub fn new(
        harness: AccountHarnessKind,
        clock: Arc<dyn RuntimeClock>,
        accounts: Arc<dyn ManagedAccounts<Pending = P, Guard = G>>,
        fences: Arc<dyn SessionLoadFences>,
    ) -> Self {
        Self {
            harness,
            accounts,
            fences,
            clock,
            state: Mutex::new(PoolState {
                workers: BTreeMap::new(),
                sessions: BTreeMap::new(),
                attachments: D::Attachments::default(),
                starts: BTreeMap::new(),
                restart_at: BTreeMap::new(),
                leases: BTreeMap::new(),
                signing_in: BTreeSet::new(),
                ending: BTreeMap::new(),
                last_load_attempt: 0,
                closed: false,
            }),
            closing: watch::channel(false).0,
            starts_unwanted: watch::channel(()).0,
            program_gone: watch::channel(()).0,
            sign_ins: Mutex::default(),
        }
    }

    #[cfg(test)]
    fn adopt_started(&self, profile: AccountProfileId, started: StartedWorker<D>) {
        let StartedWorker { door, epoch } = started;
        let mut state = self.state();
        door.apply_attachments(&state.attachments);
        state.workers.insert(profile, Worker { door, epoch });
    }

    fn state(&self) -> MutexGuard<'_, PoolState<D, G>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the endpoint still serves. It outlives any one of its workers: the
    /// next session that needs a profile's worker starts one.
    pub fn is_open(&self) -> bool {
        !self.state().closed
    }

    /// The live worker a session is placed on; never another profile's.
    pub fn door_for(&self, session: &SessionRef) -> Option<D> {
        let state = self.state();
        let placed = state.sessions.get(session)?;
        state
            .live_worker(placed.profile)
            .filter(|worker| worker.epoch == placed.epoch)
            .map(|worker| worker.door.clone())
    }

    /// Whether somebody's work on the account is starting its worker now.
    pub fn is_starting(&self, profile: AccountProfileId) -> bool {
        self.state().starts.contains_key(&profile)
    }

    /// The live worker of an account, if one runs. This starts nothing.
    pub fn live_door_of(&self, profile: AccountProfileId) -> Option<D> {
        let state = self.state();
        state.live_worker(profile).map(|worker| worker.door.clone())
    }

    pub fn live_doors(&self) -> Vec<D> {
        self.state()
            .workers
            .values()
            .filter(|worker| worker.door.is_live())
            .map(|worker| worker.door.clone())
            .collect()
    }

    /// Record an attachment for every worker, present and future.
    pub fn install_attachment(&self, record: impl FnOnce(&mut D::Attachments)) {
        let mut state = self.state();
        record(&mut state.attachments);
        for worker in state.workers.values().filter(|w| w.door.is_live()) {
            worker.door.apply_attachments(&state.attachments);
        }
    }

    pub fn with_attachments<T>(&self, read: impl FnOnce(&D::Attachments) -> T) -> T {
        read(&self.state().attachments)
    }

    /// An account's worker without a session, for a sign-in or quota check. Started when
    /// none is running. The lease keeps a change of login from stopping it during the check.
    pub async fn running_worker(
        self: &Arc<Self>,
        profile: AccountProfileId,
        spawner: Arc<dyn WorkerSpawner<D>>,
    ) -> Result<(D, WorkLease), WorkerPoolError> {
        let work = self.lease(&mut self.state(), profile)?;
        let (door, _) = self.worker_for(profile, spawner).await?;
        Ok((door, work))
    }

    /// The live worker for `profile`. When none is running this joins the start that is,
    /// or begins one. Giving up on the answer does not stop the start.
    async fn worker_for(
        self: &Arc<Self>,
        profile: AccountProfileId,
        spawner: Arc<dyn WorkerSpawner<D>>,
    ) -> StartOutcome<D> {
        let mut progress = {
            let mut state = self.state();
            if state.closed {
                return Err(WorkerPoolError::ShuttingDown(self.harness));
            }
            if state.signing_in.contains(&profile) {
                return Err(WorkerPoolError::SigningIn(self.harness));
            }
            if let Some(worker) = state.live_worker(profile) {
                return Ok((worker.door.clone(), worker.epoch));
            }
            match state.starts.get(&profile) {
                Some(running) => running.clone(),
                None => {
                    let (outcome, progress) = watch::channel(None);
                    state.starts.insert(profile, progress.clone());
                    tokio::spawn(WorkerStart::new(self.clone(), profile, spawner, outcome).run());
                    progress
                }
            }
        };
        // The start task always answers, unless it was dropped with its runtime.
        match progress.wait_for(Option::is_some).await.as_deref() {
            Ok(Some(outcome)) => outcome.clone(),
            Ok(None) | Err(_) => Err(WorkerPoolError::ShuttingDown(self.harness)),
        }
    }

    /// Wait until `at`, or until the pool closes.
    async fn pause_until(&self, at: ClockInstant) -> Result<(), WorkerPoolError> {
        let mut closing = self.closing.subscribe();
        tokio::select! {
            biased;
            _ = closing.wait_for(|closing| *closing) => {
                Err(WorkerPoolError::ShuttingDown(self.harness))
            }
            () = self.clock.sleep_until(at) => Ok(()),
        }
    }

    async fn pause(&self, delay: Duration) -> Result<(), WorkerPoolError> {
        self.pause_until(self.clock.monotonic_now() + delay).await
    }

    /// Choose the account a new session runs under. Its worker is a second step, because
    /// choosing is quick and a start may take as long as the program needs.
    pub async fn begin_create(
        self: &Arc<Self>,
        model: Option<&str>,
        spawner: Arc<dyn WorkerSpawner<D>>,
    ) -> Result<CreateOnAccount<D, P, G>, WorkerPoolError> {
        let (profile, pending) = self.accounts.select_for_create(model).await?;
        let work = self.lease(&mut self.state(), profile)?;
        Ok(CreateOnAccount {
            pool: self.clone(),
            profile,
            pending,
            spawner,
            work,
        })
    }

    /// Admit a load of a pinned session. `None` when it is already live on its
    /// worker. Otherwise the pinned profile must still be able to serve it; the
    /// session is placed on that profile's worker, started if none is running, and
    /// stays closed to prompts until the ticket is confirmed.
    pub async fn begin_load(
        self: &Arc<Self>,
        session: &SessionRef,
        spawner: Arc<dyn WorkerSpawner<D>>,
    ) -> Result<Option<LoadTicket<D, P, G>>, WorkerPoolError> {
        if let Some((profile, epoch)) = self.placement(session)? {
            let live = self.accounts.admit_dispatch(
                session,
                profile,
                epoch,
                PinnedModelLimit::WindowsOnly,
            );
            return live.await.map(|()| None);
        }
        let (profile, load) = self.accounts.acquire_pinned(session).await?;
        let work = self.lease(&mut self.state(), profile)?;
        let (_, epoch) = self.worker_for(profile, spawner).await?;
        let mut state = self.state();
        if !state.serves(profile, epoch) {
            return Err(WorkerPoolError::WorkerExited(self.harness));
        }
        // Another load of the same session can have won the wait above.
        self.fences
            .begin_load(session, profile, epoch)
            .map_err(|error| WorkerPoolError::Fence(self.harness, error))?;
        let attempt = state.place_loading(session, profile, epoch, Some(load));
        Ok(Some(LoadTicket {
            _work: work,
            pool: self.clone(),
            session: session.clone(),
            profile,
            epoch,
            attempt,
            settled: false,
        }))
    }

    /// Where a session is live, if it is placed on a worker that still serves it.
    fn placement(
        &self,
        session: &SessionRef,
    ) -> Result<Option<(AccountProfileId, DoorEpoch)>, WorkerPoolError> {
        let state = self.state();
        match state.sessions.get(session) {
            Some(placed) if !state.serves(placed.profile, placed.epoch) => Ok(None),
            Some(placed) if placed.loading.is_some() => {
                Err(WorkerPoolError::LoadInProgress(self.harness))
            }
            Some(placed) => Ok(Some((placed.profile, placed.epoch))),
            None => Ok(None),
        }
    }

    /// Admit work for a session live on its pinned profile's worker. A session that
    /// was never loaded here, or lost its worker, is refused until it is loaded.
    pub async fn admit_dispatch(
        &self,
        session: &SessionRef,
        model: PinnedModelLimit<'static>,
    ) -> Result<WorkLease, WorkerPoolError> {
        let (profile, epoch) = self
            .placement(session)?
            .ok_or(WorkerPoolError::NotLoaded(self.harness))?;
        // Leased before the account is asked, so a change of login either sees this work
        // or refuses it.
        let work = self.lease(&mut self.state(), profile)?;
        self.accounts
            .admit_dispatch(session, profile, epoch, model)
            .await?;
        Ok(work)
    }

    /// The session ended: it leaves its worker, its active load ends, and a later
    /// exhaustion no longer reaches it. Its durable pin stays for a later load.
    pub fn close_session(&self, session: &SessionRef) {
        let mut state = self.state();
        self.fences.close_session(session);
        state.sessions.remove(session);
    }

    /// A worker's process ended: its epoch dies, and its sessions lose their place
    /// and their load until each is loaded again. Answers the door, once, for the
    /// caller to stop. The account starts no other program until the caller reports that
    /// this one is really gone.
    pub fn on_worker_exited(
        self: &Arc<Self>,
        profile: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Option<(D, WorkerGone)> {
        let mut state = self.state();
        if state.workers.get(&profile)?.epoch != epoch {
            return None;
        }
        self.fences.worker_exited(profile, epoch);
        state
            .sessions
            .retain(|_, placed| (placed.profile, placed.epoch) != (profile, epoch));
        self.pause_program(&mut state, profile);
        let Worker { door, .. } = state.workers.remove(&profile)?;
        *state.ending.entry(profile).or_default() += 1;
        let ending = EndingProgram {
            pool: self.clone(),
            profile,
        };
        Some((door, WorkerGone::new(move || drop(ending))))
    }

    fn pause_program(&self, state: &mut PoolState<D, G>, profile: AccountProfileId) {
        let until = self.clock.monotonic_now() + PAUSE_AFTER_EXIT;
        state.restart_at.insert(profile, until);
    }

    /// Start no more workers and place no more sessions. Each live worker is still
    /// held until its exit is reported.
    pub fn close(&self) -> Vec<D> {
        self.state().closed = true;
        self.closing.send_replace(true);
        self.starts_unwanted.send_replace(());
        self.live_doors()
    }

    /// Wait for the starts that were running when the pool closed. Each hands its worker
    /// back to its spawner instead of publishing it.
    pub async fn finish_starts(&self) {
        loop {
            let running = self.state().starts.values().next().cloned();
            let Some(mut running) = running else {
                return;
            };
            let _answered = running.wait_for(Option::is_some).await;
        }
    }

    /// Take one unit of work on the account, unless it is signing in.
    fn lease(
        &self,
        state: &mut PoolState<D, G>,
        profile: AccountProfileId,
    ) -> Result<WorkLease, WorkerPoolError> {
        if state.signing_in.contains(&profile) {
            return Err(WorkerPoolError::SigningIn(self.harness));
        }
        Ok(WorkLease {
            _held: state.leases.entry(profile).or_default().clone(),
        })
    }

    /// Open the session to prompts, or take it off its worker again. A create brings its
    /// load only now, because until then it held it as its reservation.
    fn settle_load(
        &self,
        session: &SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
        attempt: u64,
        settled: LoadSettled<G>,
    ) -> Result<(), WorkerPoolError> {
        let mut state = self.state();
        let Some(placed) = state.sessions.get_mut(session).filter(|placed| {
            placed.loading == Some(attempt) && (placed.profile, placed.epoch) == (profile, epoch)
        }) else {
            return Err(WorkerPoolError::LoadAbandoned(self.harness));
        };
        let refused = match settled {
            LoadSettled::Loaded(created) => {
                match self.fences.confirm_load(session, profile, epoch) {
                    Ok(()) => {
                        placed.loading = None;
                        if created.is_some() {
                            placed._load = created;
                        }
                        return Ok(());
                    }
                    Err(error) => Err(WorkerPoolError::Fence(self.harness, error)),
                }
            }
            LoadSettled::NotLoaded => Ok(()),
        };
        // A refused confirmation is a failed load: nothing of it stays, so the session can
        // be loaded again.
        self.fences.fail_load(session, profile, epoch);
        state.sessions.remove(session);
        refused
    }
}

/// A load in progress. Dropped unconfirmed, the session loses its place and its
/// load, and can be loaded again.
pub struct LoadTicket<D: WorkerDoor, P: Send + 'static, G: Send + 'static> {
    _work: WorkLease,
    pool: Arc<ManagedWorkerPool<D, P, G>>,
    session: SessionRef,
    profile: AccountProfileId,
    epoch: DoorEpoch,
    attempt: u64,
    settled: bool,
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> LoadTicket<D, P, G> {
    /// The worker holds the session: it takes prompts from now on.
    pub fn confirm(mut self) -> Result<(), WorkerPoolError> {
        let confirmed = self.pool.settle_load(
            &self.session,
            self.profile,
            self.epoch,
            self.attempt,
            LoadSettled::Loaded(None),
        );
        self.settled = confirmed.is_ok();
        confirmed
    }
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> Drop for LoadTicket<D, P, G> {
    fn drop(&mut self) {
        if !self.settled {
            // Nothing to give back when the session already lost this place.
            let _ = self.pool.settle_load(
                &self.session,
                self.profile,
                self.epoch,
                self.attempt,
                LoadSettled::NotLoaded,
            );
        }
    }
}

/// A program that ended by itself, until it is gone. Dropped unreported, for a panic or a
/// runtime that stops, it holds nothing up either.
struct EndingProgram<D: WorkerDoor, P: Send + 'static, G: Send + 'static> {
    pool: Arc<ManagedWorkerPool<D, P, G>>,
    profile: AccountProfileId,
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> Drop for EndingProgram<D, P, G> {
    fn drop(&mut self) {
        let mut state = self.pool.state();
        if let Some(ending) = state.ending.get_mut(&self.profile) {
            *ending -= 1;
            if *ending == 0 {
                state.ending.remove(&self.profile);
            }
        }
        drop(state);
        self.pool.program_gone.send_replace(());
    }
}

#[path = "worker_pool_create.rs"]
mod create;
pub use create::{CreateOnAccount, CreatePlacement, CreateTicket};
#[path = "worker_pool_placement.rs"]
mod placement;
pub use placement::{ForkWork, PlacedWork};
#[path = "worker_pool_sign_in.rs"]
mod sign_in;
pub use sign_in::{WorkerGone, WorkerStopper};
#[path = "worker_pool_start.rs"]
mod start;
use start::WorkerStart;

#[cfg(test)]
#[path = "worker_pool_test.rs"]
mod tests;
