//! Changing the login of an account: its worker finishes its work, stops, and the next
//! use starts a new one under the new login.
use super::{ManagedWorkerPool, Worker, WorkerDoor, WorkerPoolError};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, PoisonError},
    time::Duration,
};
use switchboard_account_contracts::AccountProfileId;

/// How often a sign-in looks whether the account's worker is idle.
const SIGN_IN_LOOK: Duration = Duration::from_millis(500);

/// Stops a worker with one signal and answers when its program is gone.
pub trait WorkerStopper<D>: Send + Sync {
    fn stop(&self, door: D) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> ManagedWorkerPool<D, P, G> {
    /// Change an account's login. A running worker never changes its login: the account
    /// takes no new work, the worker ends the work it has, it is stopped, and `change`
    /// runs while no worker exists. However this ends, also when the caller gives up, the
    /// account takes work again, and its next use starts a worker.
    ///
    /// It waits as long as a turn runs (D204). `waiting` hears which session it waits for.
    pub async fn change_login<T>(
        &self,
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
        let _one_at_a_time = turn.lock().await;
        let _signing_in = self.begin_sign_in(profile)?;
        let mut told = None;
        let stopped = loop {
            match self.take_idle_worker(profile) {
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
        if let Some(door) = stopped {
            stopper.stop(door).await;
        }
        Ok(change.await)
    }

    fn begin_sign_in(
        &self,
        profile: AccountProfileId,
    ) -> Result<SigningIn<'_, D, P, G>, WorkerPoolError> {
        let mut state = self.state();
        if state.closed {
            return Err(WorkerPoolError::ShuttingDown(self.harness));
        }
        state.signing_in.insert(profile);
        self.fences.set_signing_in(profile, true);
        Ok(SigningIn {
            pool: self,
            profile,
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
        if leased || busy.is_some() || state.starts.contains_key(&profile) {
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

/// The account takes work again when this is dropped.
struct SigningIn<'a, D: WorkerDoor, P: Send + 'static, G: Send + 'static> {
    pool: &'a ManagedWorkerPool<D, P, G>,
    profile: AccountProfileId,
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> Drop for SigningIn<'_, D, P, G> {
    fn drop(&mut self) {
        let mut state = self.pool.state();
        state.signing_in.remove(&self.profile);
        self.pool.fences.set_signing_in(self.profile, false);
    }
}
