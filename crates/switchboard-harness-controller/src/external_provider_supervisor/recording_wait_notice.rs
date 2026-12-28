//! Whoever waits for a prompt that waits for the session log is told so, with the reason, and
//! does not wait in silence until its own time is over. The prompt goes on waiting.

use super::{ExternalProviderSupervisor, LiveOperation};
use crate::{
    provider_queue_operation_registry::timestamp_from_millis,
    session_owner_storage::RECORDING_WAIT_NOTICE,
};
use collaboration_protocol::{ConversationOperationQueueState, OperationId, QueueWait};
use provider_session_machines::session_owner::RecordingWait;
use router_clock::ClockInstant;
use std::{future::pending, sync::atomic::Ordering};

pub(super) fn queued(recording: Option<RecordingWait>) -> ConversationOperationQueueState {
    ConversationOperationQueueState::RouterQueued {
        waiting: recording.map(|wait| QueueWait {
            reason: wait.waiting_reason(),
            since: wait.since_ms.and_then(|ms| timestamp_from_millis(ms).ok()),
        }),
    }
}

impl ExternalProviderSupervisor {
    /// Ends when a caller that waits for this prompt should hear that it still waits: once at
    /// once when only a person can repair the file, else after [`RECORDING_WAIT_NOTICE`].
    /// `waits_since` is when this caller first saw the prompt wait.
    pub(super) async fn recording_wait_worth_telling(
        &self,
        operation: &OperationId,
        live: &LiveOperation,
        waits_since: &mut Option<ClockInstant>,
    ) {
        let owner = live
            .target()
            .and_then(|target| self.inner.for_session(&target)?.owners.existing(&target));
        let (Some(owner), Ok(operation)) = (owner, uuid::Uuid::parse_str(operation.as_str()))
        else {
            return pending().await;
        };
        let clock = self.inner.clock.as_ref();
        let mut sessions = owner.snapshots();
        loop {
            let recording = sessions.borrow_and_update().recording_wait_of(operation);
            let changed = if let Some(wait) = recording {
                let since = *waits_since.get_or_insert_with(|| clock.monotonic_now());
                if wait.needs_a_person()
                    && !live.told_of_broken_recording.swap(true, Ordering::Relaxed)
                {
                    return;
                }
                let due = since.after(RECORDING_WAIT_NOTICE);
                let Ok(changed) = router_clock::timeout_at(clock, due, sessions.changed()).await
                else {
                    return;
                };
                changed
            } else {
                *waits_since = None;
                sessions.changed().await
            };
            if changed.is_err() {
                return pending().await;
            }
        }
    }
}
