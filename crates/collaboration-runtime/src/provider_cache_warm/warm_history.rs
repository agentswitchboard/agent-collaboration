//! Translate a persisted UTC turn end into this process's monotonic time.
use super::{
    Arc, CacheWarmEvent, ClockInstant, Duration, MonotonicInstant, SessionRef, SessionWarmCell,
    WarmInner, WarmRun, lock, machine_instant,
};
use provider_session_machines::{
    cache_warm_machine::CacheWarm,
    cache_warm_policy::{ManagedWarmPhase, SCHEDULE_MISSED_WARM_GRACE},
};

// Reserve the interval before process start so an end two hours ago is representable
// even when the injected clock still reads zero.
pub(super) const HISTORY_WINDOW: Duration = Duration::from_secs(3 * 3600);
pub(super) fn deadline(at: MonotonicInstant) -> ClockInstant {
    ClockInstant::ZERO.after(at.elapsed().saturating_sub(HISTORY_WINDOW))
}

impl WarmInner {
    // The store lock serializes writes in polling order. Preserve observation order
    // as well, including a reload that follows a just-completed turn.
    fn queue_history(&self, operation: impl Future<Output = ()> + Send + 'static) {
        let (done, next) = tokio::sync::oneshot::channel();
        let prior = lock(&self.history_tail).replace(next);
        self.record_task(tokio::spawn(async move {
            if let Some(previous) = prior {
                let _finished = previous.await;
            }
            operation.await;
            let _observed = done.send(());
        }));
    }
    fn history_target(&self, id: &str) -> Option<SessionRef> {
        Some(SessionRef {
            endpoint: self.endpoint.clone(),
            session_id: id.to_owned().try_into().ok()?,
        })
    }
    pub(super) fn save_real_end(self: &Arc<Self>, id: &str, cell: &SessionWarmCell, managed: bool) {
        let real = if managed {
            matches!(
                cell.managed.phase(),
                ManagedWarmPhase::Busy { real: true, .. }
            )
        } else {
            matches!(cell.standalone, CacheWarm::Busy { real: true, .. })
        };
        if !real || self.submitter.history().is_none() {
            return;
        }
        let Some(target) = self.history_target(id) else {
            return;
        };
        let at = self.clock.utc_now().timestamp_millis();
        let submitter = self.submitter.clone();
        self.queue_history(async move {
            if let Some(history) = submitter.history() {
                history.record_end(&target, at).await;
            }
        });
    }

    pub(super) fn restore_history(self: &Arc<Self>, id: &str, run: WarmRun) {
        if self.submitter.history().is_none()
            || (self.standalone_cadence.is_none() && self.policy_resolver.get().is_none())
        {
            return;
        }
        let Some(target) = self.history_target(id) else {
            return;
        };
        let Some(cell) = lock(&self.sessions).sessions.get(id).cloned() else {
            return;
        };
        {
            let mut current = lock(&cell);
            if current.run != run || current.history_requested {
                return;
            }
            current.history_requested = true;
        }
        let inner = self.clone();
        let id = id.to_owned();
        self.queue_history(async move {
            let Some(history) = inner.submitter.history() else {
                return;
            };
            if let Some(end) = history.last_end(&target).await {
                inner.seed_history(&id, run, end);
            }
        });
    }
    pub(super) fn seed_history(self: &Arc<Self>, id: &str, run: WarmRun, end: i64) {
        let elapsed = self
            .clock
            .utc_now()
            .timestamp_millis()
            .saturating_sub(end)
            .max(0);
        let age = Duration::from_millis(elapsed.unsigned_abs());
        if age >= HISTORY_WINDOW {
            return;
        }
        let at = MonotonicInstant::from_elapsed(
            machine_instant(self.clock.as_ref())
                .elapsed()
                .saturating_sub(age),
        );
        let state = lock(&self.sessions);
        let Some(cell) = state.sessions.get(id) else {
            return;
        };
        let mut cell = lock(cell);
        if cell.run != run
            || !matches!(
                cell.managed.phase(),
                ManagedWarmPhase::Cold {
                    last_real_end: None
                }
            )
            || !matches!(
                cell.standalone,
                CacheWarm::Cold {
                    last_real_end: None
                }
            )
        {
            return;
        }
        if self.policy_resolver.get().is_some() {
            cell.managed.turn_started(None);
            if let Some(epoch) = cell.managed.turn_ended(at) {
                let cancel = self.replace_resolve_cancel(&mut cell);
                self.spawn_policy_resolve(id.to_owned(), run, epoch, cancel);
            }
        } else if let Some(cadence) = self.standalone_cadence {
            if age >= cadence.keep_warm_for
                || age > cadence.every.saturating_add(SCHEDULE_MISSED_WARM_GRACE)
            {
                cell.standalone = CacheWarm::Cold {
                    last_real_end: Some(at),
                };
                return;
            }
            let _ =
                self.apply_standalone(&mut cell, id, CacheWarmEvent::TurnStarted { input: None });
            let _ = self.apply_standalone(&mut cell, id, CacheWarmEvent::TurnEnded { at, cadence });
        }
    }
}
