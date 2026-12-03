#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Attempt admission and evidence on the Mac's owning SQLite store.

use std::{sync::Arc, time::Duration};

use futures_util::future::BoxFuture;
use router_clock::{RuntimeClock, timeout_at};
use switchboard_coordination_ports::schedule_tools::{
    ScheduleRunId, ScheduleRunOutcome, StartAttempt, StartScheduleRun, Timestamp,
};
use switchboard_machine_core_store::{
    PendingScheduleAttempt, PendingScheduleCursor, PendingSchedulePage, ScheduleAttemptClaim,
    ScheduleAttemptStore, ScheduleAttemptStoreError, ScheduleOutcomeWrite,
};
use tokio::sync::Mutex;

pub(crate) const MAX_RUNNING_ATTEMPTS: usize = 8;
/// Bounds mutex wait on StartScheduleRun admission so mutex wait (2s) plus SQLite busy_timeout
/// (1s) stays strictly below Central's 5-second StartScheduleRun reply deadline.
pub(crate) const ADMIT_LOCK_BUDGET: Duration = Duration::from_secs(2);

pub(crate) struct BoundedAttemptStore {
    store: Mutex<ScheduleAttemptStore>,
    clock: Arc<dyn RuntimeClock>,
}

impl BoundedAttemptStore {
    pub(crate) fn new(store: ScheduleAttemptStore, clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            store: Mutex::new(store),
            clock,
        }
    }

    #[cfg(test)]
    pub(crate) fn store_mutex(&self) -> &Mutex<ScheduleAttemptStore> {
        &self.store
    }
}

impl ScheduleAttemptStorePort for BoundedAttemptStore {
    fn admit<'call>(
        &'call self,
        start: &'call StartScheduleRun,
        available: bool,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            let deadline = self.clock.monotonic_now().after(ADMIT_LOCK_BUDGET);
            let Ok(mut store) = timeout_at(self.clock.as_ref(), deadline, self.store.lock()).await
            else {
                // Lock was not acquired; we could not inspect any existing claim, so refuse as
                // StoreBusy (CentralFault) to preserve same-attempt recovery without duplicate runs.
                return Ok(StartAdmission::StoreBusy);
            };
            if !available {
                return Ok(match store.replay(&start.run_id, start.attempt).await? {
                    Some(outcomes) => StartAdmission::Replay(outcomes),
                    None => StartAdmission::Full,
                });
            }
            Ok(
                match store
                    .admit_and_claim(&start.run_id, start.attempt, now)
                    .await?
                {
                    ScheduleAttemptClaim::Execute => StartAdmission::Execute,
                    ScheduleAttemptClaim::Replay(outcomes) => StartAdmission::Replay(outcomes),
                },
            )
        })
    }

    fn record<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
        outcome: &'call ScheduleRunOutcome,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
        self.store.record(run_id, attempt, outcome, now)
    }

    fn mark_acknowledged<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
        count: usize,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<(), ScheduleAttemptStoreError>> {
        self.store.mark_acknowledged(run_id, attempt, count, now)
    }

    fn pending_for<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
    ) -> BoxFuture<'call, Result<Option<PendingScheduleAttempt>, ScheduleAttemptStoreError>> {
        self.store.pending_for(run_id, attempt)
    }

    fn unacknowledged<'call>(
        &'call self,
        limit: usize,
        after: Option<&'call PendingScheduleCursor>,
    ) -> BoxFuture<'call, Result<PendingSchedulePage, ScheduleAttemptStoreError>> {
        self.store.unacknowledged(limit, after)
    }

    fn prune(&self, now: Timestamp) -> BoxFuture<'_, Result<u64, ScheduleAttemptStoreError>> {
        self.store.prune(now)
    }
}

pub enum StartAdmission {
    Execute,
    Replay(Vec<ScheduleRunOutcome>),
    Full,
    /// Could not inspect the owning attempt store before the admission lock budget elapsed.
    /// Replies as a link refusal (`CentralFault`) so Central preserves same-attempt recovery
    /// rather than treating an unverified claim as a proved non-start (`CapacityFull`).
    StoreBusy,
}

pub trait ScheduleAttemptStorePort: Send + Sync {
    fn admit<'call>(
        &'call self,
        start: &'call StartScheduleRun,
        available: bool,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>>;

    fn record<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
        outcome: &'call ScheduleRunOutcome,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>>;

    fn mark_acknowledged<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
        count: usize,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<(), ScheduleAttemptStoreError>>;

    fn pending_for<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
    ) -> BoxFuture<'call, Result<Option<PendingScheduleAttempt>, ScheduleAttemptStoreError>>;

    fn unacknowledged<'call>(
        &'call self,
        limit: usize,
        after: Option<&'call PendingScheduleCursor>,
    ) -> BoxFuture<'call, Result<PendingSchedulePage, ScheduleAttemptStoreError>>;

    fn prune(&self, now: Timestamp) -> BoxFuture<'_, Result<u64, ScheduleAttemptStoreError>>;
}

impl ScheduleAttemptStorePort for Mutex<ScheduleAttemptStore> {
    fn admit<'call>(
        &'call self,
        start: &'call StartScheduleRun,
        available: bool,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            let mut store = self.lock().await;
            if !available {
                return Ok(match store.replay(&start.run_id, start.attempt).await? {
                    Some(outcomes) => StartAdmission::Replay(outcomes),
                    None => StartAdmission::Full,
                });
            }
            Ok(
                match store
                    .admit_and_claim(&start.run_id, start.attempt, now)
                    .await?
                {
                    ScheduleAttemptClaim::Execute => StartAdmission::Execute,
                    ScheduleAttemptClaim::Replay(outcomes) => StartAdmission::Replay(outcomes),
                },
            )
        })
    }

    fn record<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
        outcome: &'call ScheduleRunOutcome,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            self.lock()
                .await
                .record_outcome(run_id, attempt, outcome, now)
                .await
        })
    }

    fn mark_acknowledged<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
        count: usize,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<(), ScheduleAttemptStoreError>> {
        Box::pin(async move {
            self.lock()
                .await
                .mark_acknowledged(run_id, attempt, count, now)
                .await
        })
    }

    fn pending_for<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
    ) -> BoxFuture<'call, Result<Option<PendingScheduleAttempt>, ScheduleAttemptStoreError>> {
        Box::pin(async move { self.lock().await.pending_for(run_id, attempt).await })
    }

    fn unacknowledged<'call>(
        &'call self,
        limit: usize,
        after: Option<&'call PendingScheduleCursor>,
    ) -> BoxFuture<'call, Result<PendingSchedulePage, ScheduleAttemptStoreError>> {
        Box::pin(async move { self.lock().await.unacknowledged(limit, after).await })
    }

    fn prune(&self, now: Timestamp) -> BoxFuture<'_, Result<u64, ScheduleAttemptStoreError>> {
        Box::pin(async move { self.lock().await.prune(now).await })
    }
}
