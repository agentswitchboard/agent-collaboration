//! Restore UTC anchors and keep per-turn writes ordered.
use super::{Arc, Duration, Event, InputId, SessionRef, WarmInner, WarmRun, lock, warm_instant};
use provider_session_machines::session_warm_machine::{ColdReason, IdleAnchor};
use switchboard_session_store::{WarmProgress, WarmStop};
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
    pub(super) fn persist_progress(
        &self,
        id: &str,
        anchor: IdleAnchor,
        input: Option<InputId>,
        stopped: Option<ColdReason>,
    ) {
        let Some(target) = self.history_target(id) else {
            return;
        };
        if self.submitter.history().is_none() {
            return;
        }
        let submitter = self.submitter.clone();
        self.queue_history(async move {
            let Some(history) = submitter.history() else {
                return;
            };
            if let Some(input) = input {
                let progress = WarmProgress {
                    last_real_end_ms: anchor.last_real_end.utc_ms,
                    last_turn_end_ms: anchor.last_turn_end.utc_ms,
                    pings_sent: anchor.pings_sent,
                    stopped: match stopped {
                        Some(ColdReason::CacheMissed) => Some(WarmStop::CacheMissed),
                        Some(ColdReason::LatePingDropped) => Some(WarmStop::LatePingDropped),
                        Some(ColdReason::PingBudgetExhausted { .. }) => {
                            Some(WarmStop::PingBudgetExhausted)
                        }
                        Some(ColdReason::WarmRefused) => Some(WarmStop::WarmRefused),
                        None
                        | Some(
                            ColdReason::NeverRan
                            | ColdReason::PolicyDisabled
                            | ColdReason::PolicyStale,
                        ) => None,
                    },
                };
                history.finish_ping(&target, &input, progress).await;
            } else if stopped.is_none() {
                history
                    .record_end(&target, anchor.last_real_end.utc_ms)
                    .await;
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
                inner.restore_progress(&id, run, end);
            }
        });
    }
    #[cfg(test)]
    pub(super) fn seed_history(self: &Arc<Self>, id: &str, run: WarmRun, end: i64) {
        self.restore_progress(
            id,
            run,
            WarmProgress {
                last_real_end_ms: end,
                last_turn_end_ms: end,
                pings_sent: 0,
                stopped: None,
            },
        );
    }
    fn restore_progress(self: &Arc<Self>, id: &str, run: WarmRun, progress: WarmProgress) {
        let now = warm_instant(self.clock.as_ref());
        let instant = |end: i64| {
            let mut at = now.before(Duration::from_millis(
                now.utc_ms.saturating_sub(end).max(0).unsigned_abs(),
            ));
            at.utc_ms = end;
            at
        };
        let anchor = IdleAnchor {
            last_real_end: instant(progress.last_real_end_ms),
            last_turn_end: instant(progress.last_turn_end_ms),
            pings_sent: progress.pings_sent,
        };
        let stopped = progress.stopped.map(|stop| match stop {
            WarmStop::CacheMissed => ColdReason::CacheMissed,
            WarmStop::PingBudgetExhausted => ColdReason::PingBudgetExhausted {
                pings_sent: anchor.pings_sent,
            },
            WarmStop::LatePingDropped => ColdReason::LatePingDropped,
            WarmStop::WarmRefused => ColdReason::WarmRefused,
        });
        self.observe(
            id,
            run,
            Event::HistoryRestored {
                anchor,
                stopped,
                now,
            },
        );
    }
}

impl super::WarmHistory
    for std::sync::Weak<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>
{
    fn last_end<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> futures_util::future::BoxFuture<'a, Option<switchboard_session_store::WarmProgress>> {
        Box::pin(async move {
            let store = self.upgrade()?;
            let mut store = store.lock().await;
            match store.warm_progress(target).await {
                Ok(value) => value,
                Err(_) => {
                    tracing::warn!(session_id=?target.session_id,"cannot read keep-warm history");
                    None
                }
            }
        })
    }
    fn finish_ping<'a>(
        &'a self,
        target: &'a SessionRef,
        input: &'a InputId,
        progress: switchboard_session_store::WarmProgress,
    ) -> futures_util::future::BoxFuture<'a, ()> {
        Box::pin(async move {
            if let Some(store) = self.upgrade()
                && let Err(error) = store
                    .lock()
                    .await
                    .finish_warm_ping(target, input.as_str(), progress)
                    .await
            {
                tracing::warn!(%error,"cannot finish warm ping");
            }
        })
    }
    fn record_end<'a>(
        &'a self,
        target: &'a SessionRef,
        ended_at_ms: i64,
    ) -> futures_util::future::BoxFuture<'a, ()> {
        Box::pin(async move {
            if let Some(store) = self.upgrade()
                && store
                    .lock()
                    .await
                    .record_last_real_turn_ended_at(target, ended_at_ms)
                    .await
                    .is_err()
            {
                tracing::warn!(session_id=?target.session_id,"cannot save keep-warm history");
            }
        })
    }
}
