//! Changing the login of an account: its worker finishes its work, stops, and the next
//! use starts a new one under the new login.
use super::{ManagedWorkerPool, Worker, WorkerDoor, WorkerPoolError};
use std::{
    future::Future,
    sync::{Arc, PoisonError},
    time::Duration,
};
use switchboard_account_contracts::AccountProfileId;
use tokio::sync::{OwnedMutexGuard, oneshot};

/// How often a sign-in looks whether the account's worker is idle.
const SIGN_IN_LOOK: Duration = Duration::from_millis(500);

/// Stops a worker with one signal.
pub trait WorkerStopper<D>: Send + Sync {
    /// The stop is the endpoint's own work: it goes on, and reports, also when the
    /// sign-in that asked for it was cancelled.
    fn stop(&self, door: D, gone: WorkerGone);
}

/// What a stop reports once the worker's program is gone. Until then the account takes
/// no new work, whoever still waits for it.
pub struct WorkerGone(Box<dyn FnOnce() + Send>);

impl WorkerGone {
    pub(super) fn new(report: impl FnOnce() + Send + 'static) -> Self {
        Self(Box::new(report))
    }
    pub fn report(self) {
        (self.0)();
    }
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> ManagedWorkerPool<D, P, G> {
    /// Change an account's login. A running worker never changes its login: the account
    /// takes no new work, the worker ends the work it has, it is stopped, and `change`
    /// runs while no worker exists. However this ends, also when the caller gives up, the
    /// account takes work again once no program is still being stopped, and its next use
    /// starts a worker.
    ///
    /// It waits as long as a turn runs (D204). `waiting` hears which session it waits for.
    pub async fn change_login<T>(
        self: &Arc<Self>,
        profile: AccountProfileId,
        stopper: &dyn WorkerStopper<D>,
        waiting: impl Fn(&str) + Send + Sync,
        change: impl Future<Output = T> + Send,
    ) -> Result<T, WorkerPoolError> {
        let turn = {
            let mut sign_ins = self.sign_ins.lock().unwrap_or_else(PoisonError::into_inner);
            sign_ins.entry(profile).or_default().clone()
        };
        // A second sign-in joins the wait, and never signals the worker again.
        let signing_in = self.begin_sign_in(profile, turn.lock_owned().await)?;
        let mut told = None;
        let stopped = loop {
            let running = self
                .state()
                .live_worker(profile)
                .map(|worker| worker.door.clone());
            let idle = match running {
                Some(door) => door.ask_for_work().await,
                None => Ok(()),
            };
            match idle.and_then(|()| self.take_idle_worker(profile)) {
                Ok(worker) => break worker,
                Err(session) => {
                    if session.is_some() && session != told {
                        told = session;
                        waiting(told.as_deref().unwrap_or_default());
                    }
                }
            }
            self.pause(SIGN_IN_LOOK).await?;
        };
        let _signing_in = match stopped {
            None => signing_in,
            Some(door) => {
                let (stopped, gone) = oneshot::channel();
                // The account's guard travels with the stop. A sign-in that is no longer
                // there does not take it back, and only then the account opens again.
                stopper.stop(
                    door,
                    WorkerGone::new(move || {
                        let _cancelled = stopped.send(signing_in);
                    }),
                );
                gone.await
                    .map_err(|_| WorkerPoolError::ShuttingDown(self.harness))?
            }
        };
        Ok(change.await)
    }

    fn begin_sign_in(
        self: &Arc<Self>,
        profile: AccountProfileId,
        turn: OwnedMutexGuard<()>,
    ) -> Result<SigningIn<D, P, G>, WorkerPoolError> {
        let mut state = self.state();
        if state.closed {
            return Err(WorkerPoolError::ShuttingDown(self.harness));
        }
        state.signing_in.insert(profile);
        self.fences.set_signing_in(profile, true);
        self.starts_unwanted.send_replace(());
        Ok(SigningIn {
            pool: self.clone(),
            profile,
            _one_at_a_time: turn,
        })
    }

    /// Take the account's worker off the pool once nothing runs on it. `None` when it has
    /// none. The error names the session it still works for, when one is known.
    fn take_idle_worker(&self, profile: AccountProfileId) -> Result<Option<D>, Option<String>> {
        let mut state = self.state();
        let leased = state
            .leases
            .get(&profile)
            .is_some_and(|lease| Arc::strong_count(lease) > 1);
        let busy = state
            .live_worker(profile)
            .and_then(|worker| worker.door.busy_session());
        if leased
            || busy.is_some()
            || state.starts.contains_key(&profile)
            || state.ending.contains_key(&profile)
        {
            return Err(busy);
        }
        let Some(Worker { door, epoch }) = state.workers.remove(&profile) else {
            return Ok(None);
        };
        self.fences.worker_stopped(profile, epoch);
        state
            .sessions
            .retain(|_, placed| (placed.profile, placed.epoch) != (profile, epoch));
        Ok(Some(door))
    }
}

/// The account takes work again when this is dropped, and the next sign-in may begin.
struct SigningIn<D: WorkerDoor, P: Send + 'static, G: Send + 'static> {
    pool: Arc<ManagedWorkerPool<D, P, G>>,
    profile: AccountProfileId,
    _one_at_a_time: OwnedMutexGuard<()>,
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> Drop for SigningIn<D, P, G> {
    fn drop(&mut self) {
        let mut state = self.pool.state();
        state.signing_in.remove(&self.profile);
        self.pool.fences.set_signing_in(self.profile, false);
    }
}
