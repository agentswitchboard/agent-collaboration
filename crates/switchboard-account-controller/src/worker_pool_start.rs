//! One start of one account's worker: its attempts, the pauses between them, and the
//! moment the worker is published.
use super::{
    ManagedWorkerPool, PoolState, StartOutcome, StartedWorker, Worker, WorkerDoor, WorkerGone,
    WorkerPoolError, WorkerSpawner,
};
use crate::worker_start_retries::{StartAttemptError, start_with_retries};
use router_clock::ClockInstant;
use std::sync::Arc;
use switchboard_account_contracts::{AccountProfileId, DoorEpoch};
use tokio::sync::{oneshot, watch};

/// It runs in a task of its own, so whoever waits for it may give up.
pub(super) struct WorkerStart<D: WorkerDoor, P: Send + 'static, G: Send + 'static> {
    pool: Arc<ManagedWorkerPool<D, P, G>>,
    profile: AccountProfileId,
    spawner: Arc<dyn WorkerSpawner<D>>,
    outcome: watch::Sender<Option<StartOutcome<D>>>,
}

type AttemptError = StartAttemptError<WorkerPoolError>;

/// What becomes of a worker that just started.
enum Started {
    Published,
    /// Its account signs in, or the endpoint stops. The worker did nothing wrong.
    NotWanted(WorkerPoolError),
    Dead,
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> ManagedWorkerPool<D, P, G> {
    /// Why no worker of this account is wanted now, if so.
    fn start_is_unwanted(
        &self,
        state: &PoolState<D, G>,
        profile: AccountProfileId,
    ) -> Option<WorkerPoolError> {
        if state.closed {
            Some(WorkerPoolError::ShuttingDown(self.harness))
        } else if state.signing_in.contains(&profile) {
            Some(WorkerPoolError::SigningIn(self.harness))
        } else {
            None
        }
    }

    /// Ends when the account signs in or the pool closes. A program that is not ready yet
    /// has no work, so a spawner ends it then, waits until it is gone, and answers. A
    /// program that never becomes ready would hold up the sign-in forever.
    pub async fn until_start_is_unwanted(&self, profile: AccountProfileId) -> WorkerPoolError {
        // Subscribed before the look, so a sign-in that begins in between is seen.
        let mut starts_unwanted = self.starts_unwanted.subscribe();
        loop {
            let reason = self.start_is_unwanted(&self.state(), profile);
            if let Some(reason) = reason {
                return reason;
            }
            if starts_unwanted.changed().await.is_err() {
                return WorkerPoolError::ShuttingDown(self.harness);
            }
        }
    }
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> WorkerStart<D, P, G> {
    pub(super) fn new(
        pool: Arc<ManagedWorkerPool<D, P, G>>,
        profile: AccountProfileId,
        spawner: Arc<dyn WorkerSpawner<D>>,
        outcome: watch::Sender<Option<StartOutcome<D>>>,
    ) -> Self {
        Self {
            pool,
            profile,
            spawner,
            outcome,
        }
    }

    pub(super) async fn run(self) {
        let program = format!(
            "{} for account {}",
            self.pool.harness.display_name(),
            String::from(self.profile)
        );
        let started = start_with_retries(
            program,
            || self.attempt(),
            |delay| self.pause_until(self.pool.clock.monotonic_now() + delay),
        )
        .await;
        if let Err(ended) = started {
            let error = match ended {
                StartAttemptError::Refused(error) => error,
                StartAttemptError::Failed(reason) => WorkerPoolError::StartFailed {
                    harness: self.pool.harness,
                    reason,
                },
            };
            self.answer(&mut self.pool.state(), Err(error));
        }
    }

    /// The start is over: nobody joins it any more, and whoever waits has the answer.
    fn answer(&self, state: &mut PoolState<D, G>, outcome: StartOutcome<D>) {
        state.starts.remove(&self.profile);
        self.outcome.send_replace(Some(outcome));
    }

    fn not_wanted(&self, state: &PoolState<D, G>) -> Option<WorkerPoolError> {
        self.pool.start_is_unwanted(state, self.profile)
    }

    /// Wait until `at`.
    async fn pause_until(&self, at: ClockInstant) -> Result<(), WorkerPoolError> {
        let pause = self.pool.pause_until(at);
        self.unless_not_wanted(pause).await?
    }

    /// Wait until no program of this account is still ending.
    async fn until_programs_are_gone(&self) -> Result<(), WorkerPoolError> {
        let mut gone = self.pool.program_gone.subscribe();
        let gone = async {
            loop {
                if !self.pool.state().ending.contains_key(&self.profile) {
                    return Ok(());
                }
                gone.changed()
                    .await
                    .map_err(|_| WorkerPoolError::ShuttingDown(self.pool.harness))?;
            }
        };
        self.unless_not_wanted(gone).await?
    }

    /// Wait for `wait`. A sign-in of this account and the end of the pool end it: the
    /// sign-in waits for this start, so this start does not wait on.
    async fn unless_not_wanted<T>(
        &self,
        wait: impl Future<Output = T>,
    ) -> Result<T, WorkerPoolError> {
        tokio::select! {
            biased;
            reason = self.pool.until_start_is_unwanted(self.profile) => Err(reason),
            ended = wait => Ok(ended),
        }
    }

    /// Start the worker once and publish it.
    async fn attempt(&self) -> Result<(), AttemptError> {
        let pool = &self.pool;
        let refused = StartAttemptError::Refused;
        let dead = {
            let state = pool.state();
            // The endpoint can have closed, or a sign-in begun, before this attempt.
            if let Some(reason) = self.not_wanted(&state) {
                return Err(refused(reason));
            }
            state.workers.get(&self.profile).map(|worker| worker.epoch)
        };
        // A dead worker whose exit was not reported yet still owns the old epoch.
        if let Some(epoch) = dead
            && let Some((door, gone)) = pool.on_worker_exited(self.profile, epoch)
        {
            self.spawner.discard(door, gone);
        }
        let restart_at = pool.state().restart_at.get(&self.profile).copied();
        if let Some(at) = restart_at {
            self.pause_until(at).await.map_err(refused)?;
        }
        self.until_programs_are_gone().await.map_err(refused)?;
        let StartedWorker { door, epoch } = match self.spawner.spawn_worker(self.profile).await {
            Ok(started) => started,
            Err(StartAttemptError::Failed(reason)) => {
                let mut state = pool.state();
                if let Some(reason) = self.not_wanted(&state) {
                    return Err(refused(reason));
                }
                // Its door is in the pause after a crash, for whoever starts it next.
                pool.pause_program(&mut state, self.profile);
                return Err(StartAttemptError::Failed(reason));
            }
            Err(refusal @ StartAttemptError::Refused(_)) => return Err(refusal),
        };
        match self.publish(&door, epoch) {
            Started::Published => Ok(()),
            Started::NotWanted(reason) => {
                pool.fences.worker_stopped(self.profile, epoch);
                self.stop(door).await;
                Err(refused(reason))
            }
            Started::Dead => {
                pool.fences.worker_exited(self.profile, epoch);
                pool.pause_program(&mut pool.state(), self.profile);
                self.stop(door).await;
                Err(StartAttemptError::Failed(
                    "it stopped right after it started".to_owned(),
                ))
            }
        }
    }

    fn publish(&self, door: &D, epoch: DoorEpoch) -> Started {
        let mut state = self.pool.state();
        if let Some(reason) = self.not_wanted(&state) {
            return Started::NotWanted(reason);
        }
        if !door.is_live() {
            return Started::Dead;
        }
        door.apply_attachments(&state.attachments);
        state.restart_at.remove(&self.profile);
        state.workers.insert(
            self.profile,
            Worker {
                door: door.clone(),
                epoch,
            },
        );
        self.answer(&mut state, Ok((door.clone(), epoch)));
        Started::Published
    }

    /// Stop a worker that was never published. The start is over only when its program is
    /// gone, because a sign-in changes the account's folder right after.
    async fn stop(&self, door: D) {
        let (stopped, gone) = oneshot::channel();
        let report = move || {
            let _start_dropped = stopped.send(());
        };
        self.spawner.discard(door, WorkerGone::new(report));
        // An error says that the endpoint's own tasks ended with its runtime.
        let _gone = gone.await;
    }
}

impl<D: WorkerDoor, P: Send + 'static, G: Send + 'static> Drop for WorkerStart<D, P, G> {
    /// A start that ended without an answer is not joined again.
    fn drop(&mut self) {
        if self.outcome.borrow().is_none() {
            self.pool.state().starts.remove(&self.profile);
        }
    }
}
