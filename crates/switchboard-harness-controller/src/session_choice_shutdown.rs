//! Host stop drains all worker choices after the last lane has ended.
use super::{ChoiceKind, Progress, UnsavedChoiceBook};
use collaboration_protocol::SessionRef;
use router_clock::RuntimeClock;
use std::time::Duration;
use switchboard_session_store_contracts::SessionStore;
use tokio_util::sync::CancellationToken;

const PROGRESS_INTERVAL: Duration = Duration::from_secs(10);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(10);

impl UnsavedChoiceBook {
    fn waiting(&self) -> Vec<(SessionRef, Vec<ChoiceKind>)> {
        self.history()
            .sessions
            .iter()
            .filter_map(|(session, choices)| {
                let kinds: Vec<_> = choices
                    .iter()
                    .filter_map(|(kind, choice)| {
                        matches!(choice.progress, Progress::Pending(_)).then_some(*kind)
                    })
                    .collect();
                (!kinds.is_empty()).then(|| (session.clone(), kinds))
            })
            .collect()
    }

    async fn drain(
        &self,
        store: &dyn SessionStore,
        clock: &dyn RuntimeClock,
        stop_now: &CancellationToken,
    ) {
        let mut delay = Duration::from_secs(1);
        loop {
            for (target, _) in self.waiting() {
                let mut guard = tokio::select! {
                    biased;
                    () = stop_now.cancelled() => return,
                    guard = store.lock() => guard,
                };
                self.retry(guard.as_mut(), &target, None, Some(stop_now))
                    .await;
            }
            if self.waiting().is_empty() {
                return;
            }
            tokio::select! {
                biased;
                () = stop_now.cancelled() => return,
                () = clock.sleep_for(delay) => {}
            }
            delay = (delay * 2).min(MAX_RETRY_DELAY);
        }
    }

    pub async fn finish_saves(
        &self,
        store: &dyn SessionStore,
        clock: &dyn RuntimeClock,
        stop_now: &CancellationToken,
    ) {
        let drain = self.drain(store, clock, stop_now);
        tokio::pin!(drain);
        loop {
            tokio::select! {
                biased;
                () = &mut drain => break,
                () = clock.sleep_for(PROGRESS_INTERVAL) => {
                    let sessions: Vec<_> = self.waiting().into_iter()
                        .map(|(target, _)| String::from(target.session_id))
                        .collect();
                    if !sessions.is_empty() {
                        tracing::warn!(target: "session_access", session_ids = ?sessions,
                            "Host stop waits for unsaved choices");
                    }
                }
            }
        }
        for (target, kinds) in self.waiting() {
            for kind in kinds {
                tracing::warn!(target: "session_access", session_id = %String::from(target.session_id.clone()),
                    setting = kind.name(), "second stop left this session choice unsaved");
            }
        }
    }
}
