//! Stop agent intake before waiting for the accepted session records.
use super::SessionOwnerDoor;
use crate::session_access_log;
use collaboration_protocol::SessionId;
use futures_util::future::join_all;
use std::{sync::Arc, time::Duration};
use switchboard_session_events::SaveWait;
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
            .map(|session| Arc::clone(&session.calls))
            .collect();
        let replies = join_all(calls.iter().map(|calls| calls.wait_for_replies()));
        let _drained = router_clock::timeout(self.clock.as_ref(), OPEN_REPLY_BUDGET, replies).await;
        self.end_intake().await;
    }

    async fn end_intake(&self) -> &[(SessionId, SaveWait)] {
        self.intake_ended.cancel();
        self.session_tasks.close();
        self.session_tasks.wait().await;
        // A new program can publish during connection shutdown. Freeze the
        // prefix once, before releasing the inboxes to that program.
        let waits = self.save_waits.get_or_init(|| {
            self.sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .map(|(target, session)| (target.session_id.clone(), session.saves.mark_for_stop()))
                .collect()
        });
        // The inbox closes when its worker drops. A replacement door can then
        // attach to the same save queue while this door still waits for disk.
        self.stop_readers.cancel();
        self.reader_tasks.close();
        self.reader_tasks.wait().await;
        waits
    }

    pub async fn finish_saves(&self, stop_now: &CancellationToken) {
        // The endpoint deadline can interrupt step one. No producer may still
        // be adding batches when the publications tracker reports empty.
        self.retired.cancel();
        let waits = self.end_intake().await;
        self.publications.close();
        join_all(
            waits
                .iter()
                .map(|(session, saves)| self.wait_for_records(session.clone(), saves, stop_now)),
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
        saves: &SaveWait,
        stop_now: &CancellationToken,
    ) {
        let mut reported = false;
        let status = loop {
            tokio::select! {
                biased;
                () = stop_now.cancelled() => {
                    let at_request = saves.status();
                    saves.request_immediate_stop();
                    break at_request;
                }
                () = saves.settled() => break saves.status(),
                () = self.clock.sleep_for(SAVE_PROGRESS_INTERVAL) => {
                    let waiting = saves.status();
                    if waiting.unsaved != 0 {
                        session_access_log::waiting_for_records(&session, waiting);
                        reported = true;
                    }
                }
            }
        };
        if status.unsaved != 0 || status.lost != 0 {
            session_access_log::stopped_with_unsaved_records(session, status);
        } else if reported {
            session_access_log::saved_waiting_records(session);
        }
    }
}
