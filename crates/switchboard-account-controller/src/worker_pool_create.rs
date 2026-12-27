//! A create on a managed account: its account is chosen first, then its worker runs, and
//! its session has a place there from the moment the agent names it.
use super::{
    LoadSettled, ManagedWorkerPool, WorkLease, WorkerDoor, WorkerPoolError, WorkerSpawner,
};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use switchboard_account_contracts::{AccountProfileId, DoorEpoch};
use workspace_ids::SessionRef;

/// A create whose account is chosen. Dropped, it releases the reservation.
pub struct CreateOnAccount<D: WorkerDoor, P: Send + 'static, G: Send + 'static> {
    pub(super) pool: Arc<ManagedWorkerPool<D, P, G>>,
    pub(super) profile: AccountProfileId,
    pub(super) pending: P,
    pub(super) spawner: Arc<dyn WorkerSpawner<D>>,
    pub(super) work: WorkLease,
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> CreateOnAccount<D, P, G> {
    pub fn profile(&self) -> AccountProfileId {
        self.profile
    }

    /// The account's worker, once it runs. Giving up here releases the reservation and
    /// leaves the start running.
    pub async fn on_worker(self) -> Result<(D, CreateTicket<D, P, G>), WorkerPoolError> {
        let (door, epoch) = self.pool.worker_for(self.profile, self.spawner).await?;
        Ok((
            door,
            CreateTicket {
                placement: Arc::new(CreatePlacement {
                    pool: self.pool,
                    profile: self.profile,
                    epoch,
                    placed: Mutex::default(),
                }),
                pending: self.pending,
                _work: self.work,
            },
        ))
    }
}

/// Where a create's session is on its worker, from the moment the agent names it.
#[derive(Default)]
enum CreatePlaced {
    #[default]
    NotYet,
    Loading {
        session: SessionRef,
        attempt: u64,
    },
    Ended,
}

/// A create's own place on its worker. Dropped while the session is still loading, for a
/// failure, a cancel or a panic, it takes the session off again.
pub struct CreatePlacement<D: WorkerDoor, P: Send + 'static, G: Send + 'static> {
    pub(super) pool: Arc<ManagedWorkerPool<D, P, G>>,
    pub(super) profile: AccountProfileId,
    epoch: DoorEpoch,
    placed: Mutex<CreatePlaced>,
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> CreatePlacement<D, P, G> {
    /// Place the session the agent just named, closed to prompts. This comes before its
    /// row is stored, so nobody can see a session without a place.
    pub fn place(&self, session: &SessionRef) -> Result<(), WorkerPoolError> {
        let mut placed = self.placed.lock().unwrap_or_else(PoisonError::into_inner);
        if !matches!(*placed, CreatePlaced::NotYet) {
            return Ok(());
        }
        let pool = &self.pool;
        let attempt = {
            let mut state = pool.state();
            if state.serves(self.profile, self.epoch) {
                pool.fences
                    .begin_load(session, self.profile, self.epoch)
                    .map_err(|error| WorkerPoolError::Fence(pool.harness, error))
                    .map(|()| state.place_loading(session, self.profile, self.epoch, None))
            } else {
                Err(WorkerPoolError::WorkerExited(pool.harness))
            }
        };
        match attempt {
            Ok(attempt) => {
                *placed = CreatePlaced::Loading {
                    session: session.clone(),
                    attempt,
                };
                Ok(())
            }
            Err(error) => {
                *placed = CreatePlaced::Ended;
                drop(placed);
                pool.accounts.create_settled(session);
                Err(error)
            }
        }
    }

    /// End the placement, and say so to whoever waits for the create to be over.
    fn end(&self, settled: LoadSettled<G>) -> Result<(), WorkerPoolError> {
        let placed = {
            let mut placed = self.placed.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *placed, CreatePlaced::Ended)
        };
        let CreatePlaced::Loading { session, attempt } = placed else {
            return Err(WorkerPoolError::LoadAbandoned(self.pool.harness));
        };
        let failed = matches!(settled, LoadSettled::NotLoaded);
        let ended = self
            .pool
            .settle_load(&session, self.profile, self.epoch, attempt, settled);
        if failed && ended.is_ok() {
            // Nobody else knows this session yet, so nothing about it is kept.
            self.pool.fences.close_session(&session);
        }
        self.pool.accounts.create_settled(&session);
        ended
    }
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> Drop for CreatePlacement<D, P, G> {
    fn drop(&mut self) {
        // Nothing to take back when the create already ended.
        let _ = self.end(LoadSettled::NotLoaded);
    }
}

/// A create running on the worker selected for it. Dropped unsettled, it releases the
/// reservation and takes its session off the worker.
pub struct CreateTicket<D: WorkerDoor, P: Send + 'static, G: Send + 'static> {
    placement: Arc<CreatePlacement<D, P, G>>,
    pub(super) pending: P,
    _work: WorkLease,
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> CreateTicket<D, P, G> {
    /// The place this ticket owns. It is gone once the ticket is.
    pub fn placement(&self) -> Weak<CreatePlacement<D, P, G>> {
        Arc::downgrade(&self.placement)
    }

    /// The create kept its session: pin it durably, and open it to prompts with the load
    /// it holds while it lives.
    pub async fn settle(self, session: &SessionRef) -> Result<(), WorkerPoolError> {
        self.placement.place(session)?;
        let accounts = self.placement.pool.accounts.clone();
        let load = accounts.pin_created(session, self.pending).await?;
        self.placement.end(LoadSettled::Loaded(Some(load)))
    }

    /// The same for a harness whose program holds a new session from the start. A message
    /// can have placed the session already; it keeps that place.
    pub async fn settle_live(self, session: &SessionRef) -> Result<(), WorkerPoolError> {
        let pool = &self.placement.pool;
        let pinned = pool.accounts.pin_created(session, self.pending).await;
        let placed = pinned.and_then(|load| {
            pool.place_live(session, self.placement.profile, self.placement.epoch, load)
        });
        pool.accounts.create_settled(session);
        placed.map(drop)
    }
}
