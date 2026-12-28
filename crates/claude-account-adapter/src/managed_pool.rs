//! One managed Claude endpoint: a worker per profile, every session on its own
//! pinned profile's worker, and the active load each of those sessions holds.
//!
//! Workers, sessions and attachments change under one lock, with the lifecycle's
//! fences taken inside it. So a worker is published and given its attachments at
//! once, and a worker's exit takes its epoch, its sessions and their load together.
//! The pool never starts a process: it asks a spawner, and holds the resulting door
//! without knowing what it is.
use crate::{ClaudeAdapterError, lifecycle::ClaudeSessionFences};
use std::{
    collections::BTreeMap,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use switchboard_account_contracts::{AccountProfileId, DoorEpoch};
use workspace_ids::SessionRef;

#[derive(Debug, thiserror::Error)]
pub enum ClaudePoolError {
    #[error(transparent)]
    Adapter(#[from] ClaudeAdapterError),
    /// The account controller's own refusal.
    #[error("{0}")]
    Accounts(String),
    #[error(
        "this Claude session is not loaded on its account's worker; send it a prompt to load it"
    )]
    NotLoaded,
    #[error("this Claude session is already being loaded")]
    LoadInProgress,
    #[error("the Claude account's worker exited; send the session a prompt to load it again")]
    WorkerExited,
    #[error("this load of the Claude session was abandoned; send it a prompt to load it again")]
    LoadAbandoned,
    #[error("the Claude endpoint is shutting down")]
    ShuttingDown,
}

pub type ClaudePoolFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, ClaudePoolError>> + Send + 'a>>;

/// The account controller as the pool uses it, acting for the endpoint's owner.
pub trait ClaudeManagedAccounts: Send + Sync {
    /// A selection not settled yet. Dropping it releases its reserved load.
    type Pending: Send;
    /// A live session's active load. Dropping it releases that load.
    type Guard: Send;
    /// The profile a new session runs under, for the requested model.
    fn select_for_create<'a>(
        &'a self,
        model: Option<&'a str>,
    ) -> ClaudePoolFuture<'a, (AccountProfileId, Self::Pending)>;
    /// Durably pin a session just created on the selected profile's worker at
    /// `epoch`, and make it live there.
    fn pin_created<'a>(
        &'a self,
        session: &'a SessionRef,
        epoch: DoorEpoch,
        pending: Self::Pending,
    ) -> ClaudePoolFuture<'a, Self::Guard>;
    /// The profile a session is durably pinned to, if that profile may still serve
    /// it, with the load the session will hold.
    fn acquire_pinned<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> ClaudePoolFuture<'a, (AccountProfileId, Self::Guard)>;
    /// Admit work for a session live on `profile`'s worker at `epoch`.
    fn admit_dispatch<'a>(
        &'a self,
        session: &'a SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
    ) -> ClaudePoolFuture<'a, ()>;
}

/// A running worker as the pool sees it.
pub trait ClaudeWorkerDoor: Clone + Send {
    /// What the endpoint attaches to every worker it has or will have.
    type Attachments: Default + Send;
    fn is_live(&self) -> bool;
    /// Bring the worker up to `attachments`. Repeating it adds only what is new.
    fn apply_attachments(&self, attachments: &Self::Attachments);
}

/// A worker started under its profile's isolated configuration and confirmed ready
/// on `epoch`.
pub struct StartedClaudeWorker<D> {
    pub door: D,
    pub epoch: DoorEpoch,
}

/// Starts worker processes for the pool, and reports each one's exit through
/// `ClaudeManagedPool::on_worker_exited`.
pub trait ClaudeWorkerSpawner<D>: Send + Sync {
    fn spawn_worker(
        &self,
        profile: AccountProfileId,
    ) -> ClaudePoolFuture<'_, StartedClaudeWorker<D>>;
    /// Stop a worker the pool no longer holds.
    fn discard(&self, door: D);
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
    _load: G,
}

struct PoolState<D: ClaudeWorkerDoor, G> {
    workers: BTreeMap<AccountProfileId, Worker<D>>,
    sessions: BTreeMap<SessionRef, PlacedSession<G>>,
    attachments: D::Attachments,
    /// One start at a time per profile, so a profile never gets two workers.
    starts: BTreeMap<AccountProfileId, Arc<tokio::sync::Mutex<()>>>,
    /// Numbers each load, so a ticket outliving its session's place settles nothing.
    last_load_attempt: u64,
    closed: bool,
}

impl<D: ClaudeWorkerDoor, G> PoolState<D, G> {
    fn live_worker(&self, profile: AccountProfileId) -> Option<&Worker<D>> {
        self.workers
            .get(&profile)
            .filter(|worker| worker.door.is_live())
    }
    fn serves(&self, profile: AccountProfileId, epoch: DoorEpoch) -> bool {
        self.live_worker(profile)
            .is_some_and(|worker| worker.epoch == epoch)
    }
}

pub struct ClaudeManagedPool<D: ClaudeWorkerDoor, P, G> {
    accounts: Arc<dyn ClaudeManagedAccounts<Pending = P, Guard = G>>,
    fences: Arc<dyn ClaudeSessionFences>,
    state: Mutex<PoolState<D, G>>,
}

impl<D: ClaudeWorkerDoor, P: Send, G: Send> ClaudeManagedPool<D, P, G> {
    /// The endpoint's pool with its boot worker, already confirmed.
    pub fn new(
        accounts: Arc<dyn ClaudeManagedAccounts<Pending = P, Guard = G>>,
        fences: Arc<dyn ClaudeSessionFences>,
        profile: AccountProfileId,
        boot: StartedClaudeWorker<D>,
    ) -> Self {
        let StartedClaudeWorker { door, epoch } = boot;
        Self {
            accounts,
            fences,
            state: Mutex::new(PoolState {
                workers: BTreeMap::from([(profile, Worker { door, epoch })]),
                sessions: BTreeMap::new(),
                attachments: D::Attachments::default(),
                starts: BTreeMap::new(),
                last_load_attempt: 0,
                closed: false,
            }),
        }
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

    /// The live worker for `profile`, started when none is running.
    async fn worker_for(
        &self,
        profile: AccountProfileId,
        spawner: &dyn ClaudeWorkerSpawner<D>,
    ) -> Result<(D, DoorEpoch), ClaudePoolError> {
        let running = |state: &PoolState<D, G>| {
            state
                .live_worker(profile)
                .map(|worker| (worker.door.clone(), worker.epoch))
        };
        let start = {
            let mut state = self.state();
            if state.closed {
                return Err(ClaudePoolError::ShuttingDown);
            }
            if let Some(found) = running(&state) {
                return Ok(found);
            }
            state.starts.entry(profile).or_default().clone()
        };
        let _one_start = start.lock().await;
        let dead = {
            let state = self.state();
            // The endpoint can have closed while this start waited its turn.
            if state.closed {
                return Err(ClaudePoolError::ShuttingDown);
            }
            if let Some(found) = running(&state) {
                return Ok(found);
            }
            state.workers.get(&profile).map(|worker| worker.epoch)
        };
        // A dead worker whose exit was not reported yet still owns the old epoch.
        if let Some(door) = dead.and_then(|epoch| self.on_worker_exited(profile, epoch)) {
            spawner.discard(door);
        }
        let started = spawner.spawn_worker(profile).await?;
        let epoch = started.epoch;
        let refused = {
            let mut state = self.state();
            if state.closed {
                ClaudePoolError::ShuttingDown
            } else if !started.door.is_live() {
                ClaudePoolError::WorkerExited
            } else {
                started.door.apply_attachments(&state.attachments);
                let door = started.door.clone();
                state.workers.insert(
                    profile,
                    Worker {
                        door: started.door,
                        epoch,
                    },
                );
                return Ok((door, epoch));
            }
        };
        self.fences.worker_exited(profile, epoch);
        spawner.discard(started.door);
        Err(refused)
    }

    /// Choose the profile a new session runs under and the worker to create it on.
    pub async fn begin_create(
        self: &Arc<Self>,
        model: Option<&str>,
        spawner: &dyn ClaudeWorkerSpawner<D>,
    ) -> Result<(D, ClaudeCreateTicket<D, P, G>), ClaudePoolError> {
        let (profile, pending) = self.accounts.select_for_create(model).await?;
        let (door, epoch) = self.worker_for(profile, spawner).await?;
        Ok((
            door,
            ClaudeCreateTicket {
                pool: self.clone(),
                profile,
                epoch,
                pending,
            },
        ))
    }

    /// A fork only needs the worker on the parent's profile. Keep the reservation
    /// through dispatch without placing the parent or opening a load fence.
    pub async fn fork_worker(
        &self,
        session: &SessionRef,
        spawner: &dyn ClaudeWorkerSpawner<D>,
    ) -> Result<(D, Option<G>), ClaudePoolError> {
        if let Some((profile, epoch)) = self.placement(session)? {
            self.accounts
                .admit_dispatch(session, profile, epoch)
                .await?;
            let state = self.state();
            let worker = state
                .live_worker(profile)
                .filter(|w| w.epoch == epoch)
                .ok_or(ClaudePoolError::WorkerExited)?;
            return Ok((worker.door.clone(), None));
        }
        let (profile, reservation) = self.accounts.acquire_pinned(session).await?;
        let (door, _) = self.worker_for(profile, spawner).await?;
        Ok((door, Some(reservation)))
    }

    /// Admit a load of a pinned session. `None` when it is already live on its
    /// worker. Otherwise the pinned profile must still be able to serve it; the
    /// session is placed on that profile's worker, started if none is running, and
    /// stays closed to prompts until the ticket is confirmed.
    pub async fn begin_load(
        self: &Arc<Self>,
        session: &SessionRef,
        spawner: &dyn ClaudeWorkerSpawner<D>,
    ) -> Result<Option<ClaudeLoadTicket<D, P, G>>, ClaudePoolError> {
        if let Some((profile, epoch)) = self.placement(session)? {
            let live = self.accounts.admit_dispatch(session, profile, epoch);
            return live.await.map(|()| None);
        }
        let (profile, load) = self.accounts.acquire_pinned(session).await?;
        let (_, epoch) = self.worker_for(profile, spawner).await?;
        let mut state = self.state();
        if !state.serves(profile, epoch) {
            return Err(ClaudePoolError::WorkerExited);
        }
        // Another load of the same session can have won the wait above.
        self.fences.begin_load(session, profile, epoch)?;
        state.last_load_attempt += 1;
        let attempt = state.last_load_attempt;
        state.sessions.insert(
            session.clone(),
            PlacedSession {
                profile,
                epoch,
                loading: Some(attempt),
                _load: load,
            },
        );
        Ok(Some(ClaudeLoadTicket {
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
    ) -> Result<Option<(AccountProfileId, DoorEpoch)>, ClaudePoolError> {
        let state = self.state();
        match state.sessions.get(session) {
            Some(placed) if !state.serves(placed.profile, placed.epoch) => Ok(None),
            Some(placed) if placed.loading.is_some() => Err(ClaudePoolError::LoadInProgress),
            Some(placed) => Ok(Some((placed.profile, placed.epoch))),
            None => Ok(None),
        }
    }

    /// Admit work for a session live on its pinned profile's worker. A session that
    /// was never loaded here, or lost its worker, is refused until it is loaded.
    pub async fn admit_dispatch(&self, session: &SessionRef) -> Result<(), ClaudePoolError> {
        let (profile, epoch) = self.placement(session)?.ok_or(ClaudePoolError::NotLoaded)?;
        self.accounts.admit_dispatch(session, profile, epoch).await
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
    /// caller to stop.
    pub fn on_worker_exited(&self, profile: AccountProfileId, epoch: DoorEpoch) -> Option<D> {
        let mut state = self.state();
        if state.workers.get(&profile)?.epoch != epoch {
            return None;
        }
        self.fences.worker_exited(profile, epoch);
        state
            .sessions
            .retain(|_, placed| (placed.profile, placed.epoch) != (profile, epoch));
        state.workers.remove(&profile).map(|worker| worker.door)
    }

    /// Start no more workers and place no more sessions. Each live worker is still
    /// held until its exit is reported.
    pub fn close(&self) -> Vec<D> {
        self.state().closed = true;
        self.live_doors()
    }

    fn place_created(
        &self,
        session: SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
        load: G,
    ) -> Result<(), ClaudePoolError> {
        let mut state = self.state();
        if !state.serves(profile, epoch) {
            return Err(ClaudePoolError::WorkerExited);
        }
        state.sessions.insert(
            session,
            PlacedSession {
                profile,
                epoch,
                loading: None,
                _load: load,
            },
        );
        Ok(())
    }

    fn settle_load(
        &self,
        session: &SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
        attempt: u64,
        loaded: bool,
    ) -> Result<(), ClaudePoolError> {
        let mut state = self.state();
        let Some(placed) = state.sessions.get_mut(session).filter(|placed| {
            placed.loading == Some(attempt) && (placed.profile, placed.epoch) == (profile, epoch)
        }) else {
            return Err(ClaudePoolError::LoadAbandoned);
        };
        if loaded {
            self.fences.confirm_load(session, profile, epoch)?;
            placed.loading = None;
        } else {
            self.fences.fail_load(session, profile, epoch);
            state.sessions.remove(session);
        }
        Ok(())
    }
}

/// A create running on the worker selected for it. Dropped unsettled, it releases
/// the reservation.
pub struct ClaudeCreateTicket<D: ClaudeWorkerDoor, P, G> {
    pool: Arc<ClaudeManagedPool<D, P, G>>,
    profile: AccountProfileId,
    epoch: DoorEpoch,
    pending: P,
}

impl<D: ClaudeWorkerDoor, P: Send, G: Send> ClaudeCreateTicket<D, P, G> {
    /// The harness named the session: pin it durably and keep its load while it lives.
    pub async fn settle(self, session: &SessionRef) -> Result<(), ClaudePoolError> {
        let load = self
            .pool
            .accounts
            .pin_created(session, self.epoch, self.pending)
            .await?;
        self.pool
            .place_created(session.clone(), self.profile, self.epoch, load)
    }
}

/// A load in progress. Dropped unconfirmed, the session loses its place and its
/// load, and can be loaded again.
pub struct ClaudeLoadTicket<D: ClaudeWorkerDoor, P: Send, G: Send> {
    pool: Arc<ClaudeManagedPool<D, P, G>>,
    session: SessionRef,
    profile: AccountProfileId,
    epoch: DoorEpoch,
    attempt: u64,
    settled: bool,
}

impl<D: ClaudeWorkerDoor, P: Send, G: Send> ClaudeLoadTicket<D, P, G> {
    /// The worker holds the session: it takes prompts from now on.
    pub fn confirm(mut self) -> Result<(), ClaudePoolError> {
        let confirmed =
            self.pool
                .settle_load(&self.session, self.profile, self.epoch, self.attempt, true);
        self.settled = confirmed.is_ok();
        confirmed
    }
}

impl<D: ClaudeWorkerDoor, P: Send, G: Send> Drop for ClaudeLoadTicket<D, P, G> {
    fn drop(&mut self) {
        if !self.settled {
            // Nothing to give back when the session already lost this place.
            let _ =
                self.pool
                    .settle_load(&self.session, self.profile, self.epoch, self.attempt, false);
        }
    }
}

#[cfg(test)]
#[path = "managed_pool_test.rs"]
mod tests;
