//! The writer's command surface (M19, M21): receipt events named by their request id, the body
//! store's forced writes and reads, and the indexes the command owner decides from. Receipt
//! events ride the ordinary forced groups, which force as soon as a lasting event waits (D40);
//! a body is flushed in a save of its own before any receipt names it (R78).

use switchboard_session_log::{
    BodyBlobInput, BodyBlobRead, NewSessionLogEvent, PlacedUnseenPrompt, SessionLogEventContext,
    SessionLogEventPayload, SessionLogKey, StoredReceipt, StoredTitle, WaitingEntry,
    WaitingPrompts,
};
use switchboard_session_payloads::BodyBlobId;

use super::{SessionLogCommitFailure, SessionLogReadError, SessionLogWriter};
use crate::recording_health::{RecordingBehindReason, RecordingHealth};

use switchboard_session_log::attachment_records::{AttachmentBody, StoredUpload, Upload};

impl SessionLogWriter {
    pub async fn release_immediate_files(
        &self,
        key: &SessionLogKey,
        request: &str,
    ) -> Result<(), SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .release_immediate_files(key, request)
            .await?)
    }
    pub async fn release_ended_files(
        &self,
        key: &SessionLogKey,
    ) -> Result<(), SessionLogReadError> {
        self.check_ready()?;
        Ok(self.store.lock().await.release_ended_files(key).await?)
    }
    pub async fn prior_upload(
        &self,
        session: &str,
        request: &str,
    ) -> Result<Option<StoredUpload>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .prior_upload(session, request, self.now_ms())
            .await?)
    }
    pub async fn store_upload(
        &self,
        session: &str,
        input: Upload,
    ) -> Result<Option<StoredUpload>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .store_upload(session, input, self.now_ms())
            .await?)
    }
    pub async fn prompt_attachment(
        &self,
        key: &SessionLogKey,
        sender: &workspace_ids::PersonId,
        id: &switchboard_session_payloads::AttachmentId,
        claim: Option<&str>,
    ) -> Result<Option<AttachmentBody>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .prompt_attachment(key, sender, id, claim, self.now_ms())
            .await?)
    }
    pub async fn completed_archive(
        &self,
        log_id: &str,
    ) -> Result<Option<String>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self.store.lock().await.completed_archive(log_id).await?)
    }
    /// A new event caused by the command `request_id` (R50).
    #[must_use]
    pub fn new_command_event(
        &self,
        request_id: &str,
        payload: SessionLogEventPayload,
    ) -> NewSessionLogEvent {
        NewSessionLogEvent {
            event_id: self.mint_event_id(),
            request_id: request_id.to_owned(),
            payload,
            context: SessionLogEventContext::default(),
        }
    }

    /// Flushes one body in a forced save of its own, before any receipt names it (R78).
    pub async fn write_body_blob(
        &self,
        input: &BodyBlobInput,
    ) -> Result<(), SessionLogCommitFailure> {
        self.check_ready()
            .map_err(|_| SessionLogCommitFailure::NotSaved(RecordingBehindReason::Recovering))?;
        let written = self
            .store
            .lock()
            .await
            .write_body_blob(input, self.now_ms())
            .await
            .map_err(|error| SessionLogCommitFailure::NotSaved(error.trouble().into()))?;
        if written {
            Ok(())
        } else {
            Err(SessionLogCommitFailure::NotSaved(
                RecordingBehindReason::Unavailable,
            ))
        }
    }

    /// Releases a body after the event recording that its prompt ended unplaced was flushed.
    pub async fn release_body_blob(
        &self,
        blob_id: &BodyBlobId,
    ) -> Result<(), SessionLogCommitFailure> {
        self.check_ready()
            .map_err(|_| SessionLogCommitFailure::NotSaved(RecordingBehindReason::Recovering))?;
        self.store
            .lock()
            .await
            .release_body_blob(blob_id, self.now_ms())
            .await
            .map_err(|error| SessionLogCommitFailure::NotSaved(error.trouble().into()))
    }

    /// A range of a session's body, or all of it when `max_bytes` is `None`.
    pub async fn read_body_blob(
        &self,
        session: &SessionLogKey,
        blob_id: &BodyBlobId,
        offset: u64,
        max_bytes: Option<u64>,
    ) -> Result<BodyBlobRead, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .read_body_blob(session, blob_id, offset, max_bytes)
            .await?)
    }

    /// A request's standing in a session, if it is on record.
    pub async fn receipt(
        &self,
        session: &SessionLogKey,
        request_id: &str,
    ) -> Result<Option<StoredReceipt>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self.store.lock().await.receipt(session, request_id).await?)
    }

    /// Every event of the session's current history caused by `request_id`, in order.
    pub async fn request_events(
        &self,
        session: &SessionLogKey,
        request_id: &str,
    ) -> Result<Vec<switchboard_session_log::StoredSessionLogEvent>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .request_events(session, request_id)
            .await?)
    }

    /// Every prompt the agent took and no output has yet been seen answering, in the order
    /// they were placed (R62).
    pub async fn placed_unseen_prompts(
        &self,
        session: &SessionLogKey,
    ) -> Result<Vec<PlacedUnseenPrompt>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .placed_unseen_prompts(session)
            .await?)
    }

    /// Every session whose current history holds a placed prompt no output has yet been seen
    /// answering (R62).
    pub async fn sessions_with_placed_prompts(
        &self,
    ) -> Result<Vec<SessionLogKey>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .sessions_with_placed_prompts()
            .await?)
    }

    /// Session keys only. A watch still has to check the queue's current state.
    pub async fn sessions_with_waiting_prompts(
        &self,
    ) -> Result<Vec<SessionLogKey>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .sessions_with_waiting_prompts()
            .await?)
    }

    /// The next fixed place an item may be given in the session's current history.
    pub async fn next_item_place(
        &self,
        session: &SessionLogKey,
    ) -> Result<Option<u64>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self.store.lock().await.next_item_place(session).await?)
    }

    /// The session's waiting list now, first in first out.
    pub async fn waiting_prompts(
        &self,
        session: &SessionLogKey,
    ) -> Result<WaitingPrompts, SessionLogReadError> {
        self.check_ready()?;
        let waiting = self.store.lock().await.waiting_prompts(session).await?;
        if !waiting.unreadable_request_ids.is_empty() {
            tracing::warn!(session = session.as_str(), request_ids = ?waiting.unreadable_request_ids,
                "skipping unreadable waiting prompts");
        }
        Ok(waiting)
    }

    /// The session's waiting list rebuilt from its receipt events alone.
    pub async fn rebuild_waiting_prompts_from_log(
        &self,
        session: &SessionLogKey,
    ) -> Result<Vec<WaitingEntry>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .rebuild_waiting_prompts_from_log(session)
            .await?)
    }

    /// The bytes every session's waiting entries hold, queued or paused, a body kept by
    /// reference counted whole (R66, A20).
    pub async fn total_waiting_bytes(&self) -> Result<usize, SessionLogReadError> {
        self.check_ready()?;
        Ok(self.store.lock().await.total_waiting_bytes().await?)
    }

    /// The next FIFO place for a new waiting entry.
    pub async fn next_queue_order(
        &self,
        session: &SessionLogKey,
    ) -> Result<u32, SessionLogReadError> {
        self.check_ready()?;
        Ok(self.store.lock().await.next_queue_order(session).await?)
    }

    /// The sender's last admitted prompt sequence, 0 before the first (R69).
    pub async fn sender_last_sequence(
        &self,
        session: &SessionLogKey,
        sender: &str,
    ) -> Result<u64, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .sender_last_sequence(session, sender)
            .await?)
    }

    /// The Router's own title for a session (R75).
    pub async fn latest_title(
        &self,
        session: &SessionLogKey,
    ) -> Result<Option<StoredTitle>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self.store.lock().await.latest_title(session).await?)
    }

    /// Renames Central can accept and counts of skipped rows.
    pub async fn unpublished_titles(
        &self,
    ) -> Result<switchboard_session_log::UnpublishedTitles, SessionLogReadError> {
        self.check_ready()?;
        Ok(self.store.lock().await.unpublished_titles().await?)
    }

    /// Records that Central's list matches the title event `title_event_number`.
    pub async fn mark_title_published(
        &self,
        session: &SessionLogKey,
        title_event_number: u64,
    ) -> Result<(), SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .mark_title_published(session, title_event_number, self.now_ms())
            .await?)
    }

    /// Whether the session's recording is behind because the file cannot be written at all
    /// (full, damaged, unavailable or busy past A19): the case D46 sends a stop once for.
    #[must_use]
    pub fn recording_cannot_write(&self, session: &SessionLogKey) -> bool {
        matches!(
            self.recording_health(session),
            RecordingHealth::Behind(
                RecordingBehindReason::Full
                    | RecordingBehindReason::Damaged
                    | RecordingBehindReason::Unavailable
                    | RecordingBehindReason::Busy
            )
        )
    }
}
