//! The writer's one loop: it seals waiting requests into groups, and tries a file that was busy
//! or full again while nothing else is saved.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::{MAX_GROUP_MEMBERS, SessionLogWriter, SessionLogWriterTask, WriterRequest};
use crate::{
    recording_health::{BUSY_RECOVERY_PROBE_INTERVAL, RecordingBehindReason},
    session_saves::RetryDelay,
};

impl SessionLogWriterTask {
    /// Forces one sealed group at a time until shutdown. Saves wait for startup repair.
    pub async fn run(mut self, shutdown: CancellationToken) {
        let mut readiness = self.writer.readiness();
        tokio::select! {
            biased;
            () = shutdown.cancelled() => return,
            () = readiness.wait_ready() => {}
        }
        let writer = Arc::clone(&self.writer);
        let mut full_delay = RetryDelay::default();
        loop {
            let first = tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                request = self.requests.recv() => match request {
                    Some(request) => request,
                    None => return,
                },
                () = recovery_probe_due(&writer, &mut full_delay) => {
                    probe_store(&writer).await;
                    continue;
                }
            };
            let mut group = vec![first];
            while group.len() < MAX_GROUP_MEMBERS {
                match self.requests.try_recv() {
                    Ok(request) => group.push(request),
                    Err(_) => break,
                }
            }
            #[cfg(any(test, feature = "test-support"))]
            {
                *writer.queue_count() -= group.len();
            }
            // A lasting event is saved ahead of drafts ready at the same moment.
            group.sort_by_key(|request| matches!(request, WriterRequest::Draft { .. }));
            self.force_group(group).await;
            full_delay = RetryDelay::default();
        }
    }
}

/// A reservation can be released without another request reaching the writer.
/// Keep scheduling the wake while Full, but only probe the file when idle.
async fn recovery_probe_due(writer: &SessionLogWriter, full_delay: &mut RetryDelay) {
    let trouble = writer.health_state().store_trouble();
    match trouble {
        Some(RecordingBehindReason::Busy) => {
            writer.clock.sleep_for(BUSY_RECOVERY_PROBE_INTERVAL).await
        }
        Some(RecordingBehindReason::Full) => writer.clock.sleep_for(full_delay.next_pause()).await,
        _ => std::future::pending::<()>().await,
    }
}

/// Taking the lock lets an idle writer admit another attempt without creating a record.
async fn probe_store(writer: &SessionLogWriter) {
    if !writer.health_state().can_probe() {
        return;
    }
    let mut store = writer.store.lock().await;
    if !writer.health_state().can_probe() {
        return;
    }
    if store.probe_writable().await.is_ok() {
        let mut health = writer.health_state();
        let was_blocked = health.store_trouble().is_some();
        health.probe_succeeded();
        if was_blocked && health.store_trouble().is_none() {
            writer.recording_advanced(true, &[], &[]);
            writer.may_be_current.send_replace(());
        }
    }
}
