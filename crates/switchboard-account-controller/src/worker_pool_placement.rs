//! Sessions of a harness whose program loads a session by itself, when it is first asked for
//! it. They take a place on their account's worker, and no load of ours can fail there.
use super::{
    ManagedWorkerPool, PlacedSession, WorkLease, Worker, WorkerDoor, WorkerPoolError, WorkerSpawner,
};
use std::sync::Arc;
use switchboard_account_contracts::{AccountProfileId, DoorEpoch, PinnedModelLimit};
use workspace_ids::SessionRef;

/// Holds the worker through fork dispatch and reserves load for a cold parent.
pub struct ForkWork<G> {
    _worker: WorkLease,
    _reservation: Option<G>,
}

/// A session's worker, for as long as the work on it is held.
pub struct PlacedWork<D> {
    pub door: D,
    pub epoch: DoorEpoch,
    pub work: WorkLease,
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> ManagedWorkerPool<D, P, G> {
    /// A fork needs its parent's account, but does not load or place the parent.
    pub async fn fork_worker(
        self: &Arc<Self>,
        session: &SessionRef,
        spawner: Arc<dyn WorkerSpawner<D>>,
    ) -> Result<(D, ForkWork<G>), WorkerPoolError> {
        let (door, work, reservation) = if let Some((profile, epoch)) = self.placement(session)? {
            let work = self.lease(&mut self.state(), profile)?;
            self.accounts
                .admit_dispatch(session, profile, epoch, PinnedModelLimit::WindowsOnly)
                .await?;
            let (door, _) = self
                .placed_on(session, profile)
                .filter(|(_, current)| *current == epoch)
                .ok_or(WorkerPoolError::WorkerExited(self.harness))?;
            (door, work, None)
        } else {
            let (profile, reservation) = self.accounts.acquire_pinned(session).await?;
            let (door, work) = self.running_worker(profile, spawner).await?;
            (door, work, Some(reservation))
        };
        Ok((
            door,
            ForkWork {
                _worker: work,
                _reservation: reservation,
            },
        ))
    }

    /// The running worker of `profile` with this session on it, for a caller that already
    /// knows the account. A session that has its place is admitted there; another one is
    /// acquired on its account, whose worker is started if none runs.
    pub async fn ensure_placed(
        self: &Arc<Self>,
        session: &SessionRef,
        profile: AccountProfileId,
        spawner: Arc<dyn WorkerSpawner<D>>,
        model: PinnedModelLimit<'static>,
    ) -> Result<PlacedWork<D>, WorkerPoolError> {
        // Leased before anything is asked, so a change of login sees this work or refuses it.
        let work = self.lease(&mut self.state(), profile)?;
        if let Some((door, epoch)) = self.placed_on(session, profile) {
            self.accounts
                .admit_on(session, profile, epoch, model)
                .await?;
            return Ok(PlacedWork { door, epoch, work });
        }
        let load = self.accounts.acquire_on(session, profile).await?;
        let (_, epoch) = self.worker_for(profile, spawner).await?;
        // Another caller can have won meanwhile. Then this load ends unused.
        let door = self.place_live(session, profile, epoch, load)?;
        Ok(PlacedWork { door, epoch, work })
    }

    /// The live worker of `profile`, if the session is on it.
    fn placed_on(&self, session: &SessionRef, profile: AccountProfileId) -> Option<(D, DoorEpoch)> {
        let state = self.state();
        let placed = state.sessions.get(session)?;
        let Worker { door, epoch } = state.live_worker(profile)?;
        placed
            .is_open_on(profile, *epoch)
            .then(|| (door.clone(), *epoch))
    }

    /// Place the session, open to work at once, or keep the place it has there. A place on a
    /// worker that is gone, or on another account, is given up first.
    pub(super) fn place_live(
        &self,
        session: &SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
        load: G,
    ) -> Result<D, WorkerPoolError> {
        // One lock for all of it: nobody sees the session without its place, or half placed.
        let mut state = self.state();
        let door = state
            .live_worker(profile)
            .filter(|worker| worker.epoch == epoch)
            .map(|worker| worker.door.clone())
            .ok_or(WorkerPoolError::WorkerExited(self.harness))?;
        match state.sessions.get(session) {
            Some(placed) if placed.is_open_on(profile, epoch) => return Ok(door),
            Some(_) => {
                self.fences.close_session(session);
                state.sessions.remove(session);
            }
            None => {}
        }
        let fence = |error| WorkerPoolError::Fence(self.harness, error);
        self.fences
            .begin_load(session, profile, epoch)
            .map_err(fence)?;
        if let Err(error) = self.fences.confirm_load(session, profile, epoch) {
            self.fences.fail_load(session, profile, epoch);
            return Err(fence(error));
        }
        state.sessions.insert(
            session.clone(),
            PlacedSession {
                profile,
                epoch,
                loading: None,
                _load: Some(load),
            },
        );
        Ok(door)
    }
}
