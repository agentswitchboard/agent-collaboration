//! Stop agent intake before waiting for the accepted session records.
use super::SessionOwnerDoor;
use crate::{session_access_log, session_owner_publication::PendingPublications};
use collaboration_protocol::SessionId;
use futures_util::future::join_all;
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

const OPEN_REPLY_BUDGET: Duration = Duration::from_secs(10);
const SAVE_PROGRESS_INTERVAL: Duration = Duration::from_secs(10);

impl SessionOwnerDoor {
    pub async fn shutdown(&self) {
        self.shutdown_with_stop_now(&CancellationToken::new()).await;
    }

    pub async fn shutdown_with_stop_now(&self, stop_now: &CancellationToken) {
        self.finish_agent_work().await;
        self.finish_saves(stop_now).await;
    }

    pub async fn finish_agent_work(&self) {
        self.retired.cancel();
        let calls: Vec<_> = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .map(|session| {
                session.pending.begin_stop();
                Arc::clone(&session.calls)
            })
            .collect();
        let replies = join_all(calls.iter().map(|calls| calls.wait_for_replies()));
        let _drained = router_clock::timeout(self.clock.as_ref(), OPEN_REPLY_BUDGET, replies).await;
        self.end_intake().await;
    }

    async fn end_intake(&self) {
        self.intake_ended.cancel();
        self.session_tasks.close();
        self.session_tasks.wait().await;
    }

    pub async fn finish_saves(&self, stop_now: &CancellationToken) {
        // The endpoint deadline can interrupt step one. No producer may still
        // be adding batches when the publications tracker reports empty.
        if !self.intake_ended.is_cancelled() {
            self.retired.cancel();
            for session in self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .values()
            {
                session.pending.begin_stop();
            }
        }
        self.end_intake().await;
        self.publications.close();
        let sessions: Vec<_> = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(target, session)| (target.session_id.clone(), session.pending.clone()))
            .collect();
        join_all(
            sessions
                .into_iter()
                .map(|(session, pending)| self.wait_for_records(session, pending, stop_now)),
        )
        .await;
        tokio::select! {
            () = self.publications.wait() => {}
            () = stop_now.cancelled() => {}
        }
        self.shutdown.cancel();
        self.tasks.close();
        self.tasks.wait().await;
    }

    async fn wait_for_records(
        &self,
        session: SessionId,
        pending: Arc<PendingPublications>,
        stop_now: &CancellationToken,
    ) {
        let mut reported = false;
        let mut next_report = self.clock.monotonic_now().after(SAVE_PROGRESS_INTERVAL);
        loop {
            let settled = pending.settled.notified();
            if pending.is_empty() || stop_now.is_cancelled() {
                let backlog = pending.at_stop(self.clock.as_ref());
                if backlog.waiting_publications != 0 || backlog.refused_publications != 0 {
                    session_access_log::stopped_with_unsaved_records(session, backlog);
                } else if reported {
                    session_access_log::saved_waiting_records(session);
                }
                return;
            }
            tokio::select! {
                biased;
                () = stop_now.cancelled() => {}
                () = settled => {}
                () = self.clock.sleep_until(next_report) => {
                    let waiting = pending.at_stop(self.clock.as_ref());
                    if waiting.waiting_publications != 0 {
                        session_access_log::waiting_for_records(&session, waiting);
                        reported = true;
                    }
                    next_report = self.clock.monotonic_now().after(SAVE_PROGRESS_INTERVAL);
                }
            }
        }
    }
}
