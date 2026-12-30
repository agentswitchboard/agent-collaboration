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
use tokio::sync::{Mutex, watch};

/// Bounds local mutex wait on StartScheduleRun admission using the advisory `reply_budget_ms`
/// hint (minus `SQLITE_BUSY_MARGIN`) when present, capped at 2 seconds. Because wire backpressure
/// or network transit can still elapse after Central encodes the frame, this bound is advisory;
/// Central's `AnswerLost` same-attempt recovery and `ScheduleAttemptStore` idempotency keep late
/// admission safe without duplicate execution.
pub(crate) const ADMIT_LOCK_BUDGET: Duration = Duration::from_secs(2);
/// Room reserved for SQLite busy_timeout (1s) when pacing local mutex wait from `reply_budget_ms`.
pub(crate) const SQLITE_BUSY_MARGIN: Duration = Duration::from_secs(1);

pub(crate) fn lock_budget_for(start: &StartScheduleRun) -> Option<Duration> {
    match start.reply_budget_ms {
        Some(ms) => Duration::from_millis(u64::from(ms))
            .checked_sub(SQLITE_BUSY_MARGIN)
            .map(|remaining| remaining.min(ADMIT_LOCK_BUDGET)),
        None => Some(ADMIT_LOCK_BUDGET),
    }
}

pub(crate) struct BoundedAttemptStore {
    store: Mutex<ScheduleAttemptStore>,
    clock: Arc<dyn RuntimeClock>,
    stop: watch::Receiver<bool>,
}

impl BoundedAttemptStore {
    pub(crate) fn new(
        store: ScheduleAttemptStore,
        clock: Arc<dyn RuntimeClock>,
        stop: watch::Receiver<bool>,
    ) -> Self {
        Self {
            store: Mutex::new(store),
            clock,
            stop,
        }
    }

    #[cfg(test)]
    pub(crate) fn store_mutex(&self) -> &Mutex<ScheduleAttemptStore> {
        &self.store
    }
}

impl ScheduleAttemptStorePort for BoundedAttemptStore {
    fn accepted_without_terminal(
        &self,
    ) -> BoxFuture<'_, Result<Vec<AcceptedAttemptRow>, ScheduleAttemptStoreError>> {
        self.store.accepted_without_terminal()
    }
    fn record_context<'a>(
        &'a self,
        id: &'a ScheduleRunId,
        attempt: StartAttempt,
        outcome: &'a ScheduleRunOutcome,
        now: Timestamp,
        context: Option<&'a AcceptedTurnContext>,
    ) -> BoxFuture<'a, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
        self.store
            .record_context(id, attempt, outcome, now, context)
    }
    fn admit<'call>(
        &'call self,
        start: &'call StartScheduleRun,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            let Some(budget) = lock_budget_for(start) else {
                return Ok(StartAdmission::StoreBusy);
            };
            let mut stop = self.stop.clone();
            if *stop.borrow() {
                return Ok(StartAdmission::StoreBusy);
            }
            let mut store = if budget.is_zero() {
                let Ok(guard) = self.store.try_lock() else {
                    return Ok(StartAdmission::StoreBusy);
                };
                guard
            } else {
                let deadline = self.clock.monotonic_now().after(budget);
                tokio::select! {
                    biased;
                    () = async { let _ = stop.wait_for(|stopped| *stopped).await; } => {
                        return Ok(StartAdmission::StoreBusy);
                    }
                    locked = timeout_at(self.clock.as_ref(), deadline, self.store.lock()) => {
                        let Ok(guard) = locked else {
                            // Lock was not acquired; we could not inspect any existing claim, so refuse as
                            // StoreBusy (CentralFault) to preserve same-attempt recovery without duplicate runs.
                            return Ok(StartAdmission::StoreBusy);
                        };
                        guard
                    }
                }
            };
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
    /// Could not inspect the owning attempt store before the admission lock budget elapsed.
    /// Replies as a link refusal (`CentralFault`) so Central preserves same-attempt recovery
    /// rather than treating an unverified claim as a proved non-start.
    StoreBusy,
}

use switchboard_machine_core_store::{AcceptedAttemptRow, AcceptedTurnContext};
pub trait ScheduleAttemptStorePort: Send + Sync {
    fn accepted_without_terminal(
        &self,
    ) -> BoxFuture<'_, Result<Vec<AcceptedAttemptRow>, ScheduleAttemptStoreError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn record_context<'a>(
        &'a self,
        id: &'a ScheduleRunId,
        attempt: StartAttempt,
        outcome: &'a ScheduleRunOutcome,
        now: Timestamp,
        context: Option<&'a AcceptedTurnContext>,
    ) -> BoxFuture<'a, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
        let _ = context;
        self.record(id, attempt, outcome, now)
    }
    fn admit<'call>(
        &'call self,
        start: &'call StartScheduleRun,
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
    fn accepted_without_terminal(
        &self,
    ) -> BoxFuture<'_, Result<Vec<AcceptedAttemptRow>, ScheduleAttemptStoreError>> {
        Box::pin(async move { self.lock().await.accepted_without_terminal().await })
    }
    fn record_context<'a>(
        &'a self,
        id: &'a ScheduleRunId,
        attempt: StartAttempt,
        outcome: &'a ScheduleRunOutcome,
        now: Timestamp,
        context: Option<&'a AcceptedTurnContext>,
    ) -> BoxFuture<'a, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            self.lock()
                .await
                .record_with_context(id, attempt, outcome, now, context)
                .await
        })
    }
    fn admit<'call>(
        &'call self,
        start: &'call StartScheduleRun,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            let mut store = self.lock().await;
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
