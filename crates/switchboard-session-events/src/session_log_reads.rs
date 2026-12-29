//! Client reads use the repaired file. Command and retry decisions stay on the writer.
use std::sync::Arc;
use switchboard_session_log::{
    CapturedPosition, HistoryStanding, ItemAsOf, ItemCut, PlaceWindow, SearchHit, SearchReadScope,
    SessionLogHead, SessionLogHistoryId, SessionLogKey, SessionLogReader, SessionLogStoreError,
    StoredSessionLogEvent,
};
use tokio_util::sync::CancellationToken;

use super::{SessionLogDurableCut, SessionLogReadError, SessionLogWriter};

impl super::SessionLogWriterTask {
    pub fn writer_handle(&self) -> Arc<SessionLogWriter> {
        Arc::clone(&self.writer)
    }
}

impl SessionLogWriter {
    fn reader(&self) -> Result<&SessionLogReader, SessionLogReadError> {
        self.check_ready()?;
        self.reader.get().ok_or(SessionLogReadError::Recovering)
    }

    /// After joining the writer task, drain both reader pools before the closing checkpoint.
    pub async fn close_log(
        &self,
        stop_now: &CancellationToken,
    ) -> Result<(), SessionLogStoreError> {
        if let Some(reader) = self.reader.get() {
            tokio::select! {
                biased;
                () = reader.close() => {}
                () = stop_now.cancelled() => {}
            }
        }
        self.store.lock().await.close_writer().await
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn close_when_last(self: Arc<Self>) -> Result<(), SessionLogStoreError> {
        if let Ok(writer) = Arc::try_unwrap(self) {
            writer.close_log(&CancellationToken::new()).await?;
        }
        Ok(())
    }

    pub(crate) async fn refill_or_backfill(
        &self,
        key: &SessionLogKey,
        items: Vec<switchboard_session_payloads::Item>,
    ) -> Result<
        Vec<(
            switchboard_session_log::SessionLogEventPayload,
            switchboard_session_log::SessionLogEventContext,
        )>,
        SessionLogStoreError,
    > {
        self.store.lock().await.refill_or_backfill(key, items).await
    }
    pub async fn turn_for_input(
        &self,
        key: &SessionLogKey,
        input: &str,
    ) -> Result<
        Option<(SessionLogHistoryId, switchboard_session_payloads::TurnId)>,
        SessionLogReadError,
    > {
        Ok(self.reader()?.turn_for_input(key, input).await?)
    }
    pub async fn turn_end_outcome(
        &self,
        key: &SessionLogKey,
        turn: &switchboard_session_payloads::TurnId,
    ) -> Result<Option<switchboard_session_log::TurnEndOutcome>, SessionLogReadError> {
        Ok(self.reader()?.turn_end_outcome(key, turn).await?)
    }
    pub async fn turn_assistant_reply_text(
        &self,
        key: &SessionLogKey,
        history: &SessionLogHistoryId,
        turn: &switchboard_session_payloads::TurnId,
    ) -> Result<Option<String>, SessionLogReadError> {
        Ok(self
            .reader()?
            .turn_assistant_reply_text(key, history, turn)
            .await?)
    }
    pub async fn item_agent_message_id(
        &self,
        key: &SessionLogKey,
        item: &switchboard_session_payloads::ItemId,
    ) -> Result<Option<String>, SessionLogStoreError> {
        self.store
            .lock()
            .await
            .item_agent_message_id(key, item)
            .await
    }
    pub async fn recent_session_keys(
        &self,
        workspace: &workspace_ids::WorkspaceId,
    ) -> Result<Vec<SessionLogKey>, SessionLogReadError> {
        Ok(self.reader()?.recent_session_keys(workspace).await?)
    }

    pub async fn saved_head(
        &self,
        session: &SessionLogKey,
    ) -> Result<Option<SessionLogHead>, SessionLogReadError> {
        Ok(self.reader()?.saved_head(session).await?)
    }

    /// A first save may still be creating the log or binding its workspace.
    /// If the saved view cannot confirm it, wait for the writer and return its answer once.
    pub async fn head_after_first_save(
        &self,
        session: &SessionLogKey,
        saved_matches: impl FnOnce(&SessionLogHead) -> bool,
    ) -> Result<Option<SessionLogHead>, SessionLogReadError> {
        if let Some(head) = self.saved_head(session).await?
            && saved_matches(&head)
        {
            return Ok(Some(head));
        }
        self.head(session).await
    }

    /// The release check does not wait for a save in progress and sees the workspace from before it.
    pub async fn release_check_head(
        &self,
        session: &SessionLogKey,
    ) -> Result<Option<SessionLogHead>, SessionLogReadError> {
        Ok(self.reader()?.release_head(session).await?)
    }

    pub async fn item_open_at(
        &self,
        history: &SessionLogHistoryId,
        item: &str,
        at: u64,
    ) -> Result<bool, SessionLogReadError> {
        Ok(self.reader()?.item_open_at(history, item, at).await?)
    }

    /// A session's current history and newest saved number, if it has a log.
    pub async fn head(
        &self,
        session: &SessionLogKey,
    ) -> Result<Option<SessionLogHead>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self.store.lock().await.head(session).await?)
    }

    /// A session's head now and the last turn its current history started, read fresh: the
    /// idle state an explicit start names (R64).
    pub async fn current_idle_head(
        &self,
        session: &SessionLogKey,
    ) -> Result<
        Option<(SessionLogHead, Option<switchboard_session_payloads::TurnId>)>,
        SessionLogReadError,
    > {
        self.check_ready()?;
        Ok(self.store.lock().await.current_idle_head(session).await?)
    }

    /// The committed durable cut of a session: its history and every event after `after`.
    pub async fn durable_cut(
        &self,
        session: &SessionLogKey,
        after: u64,
    ) -> Result<Option<SessionLogDurableCut>, SessionLogReadError> {
        self.durable_cut_after(session, None, after).await
    }

    pub(crate) async fn durable_cut_after(
        &self,
        session: &SessionLogKey,
        covered_history: Option<&SessionLogHistoryId>,
        after: u64,
    ) -> Result<Option<SessionLogDurableCut>, SessionLogReadError> {
        let Some((head, events_after, events)) = self
            .reader()?
            .durable_cut(session, covered_history, after)
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(SessionLogDurableCut {
            history_id: head.history_id,
            events_after,
            durable_end: head.newest_event_number,
            events,
        }))
    }

    pub(crate) async fn retry_events_after(
        &self,
        history: &SessionLogHistoryId,
        after: u64,
        limit: u32,
    ) -> Result<Vec<StoredSessionLogEvent>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .events_after(history, after, limit)
            .await?)
    }

    pub(crate) async fn retry_item_as_of(
        &self,
        history: &SessionLogHistoryId,
        item: &str,
        at: u64,
    ) -> Result<Option<ItemAsOf>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .item_as_of(history, item, at)
            .await?)
    }

    pub async fn open_waits_at(
        &self,
        history_id: &SessionLogHistoryId,
        as_of: u64,
    ) -> Result<Vec<switchboard_session_log::OpenApprovalWaitRow>, SessionLogReadError> {
        Ok(self.reader()?.open_waits_at(history_id, as_of).await?)
    }

    /// The saved events of a history after `after`, in order, at most `limit`.
    pub async fn events_after(
        &self,
        history_id: &SessionLogHistoryId,
        after: u64,
        limit: u32,
    ) -> Result<Vec<StoredSessionLogEvent>, SessionLogReadError> {
        Ok(self
            .reader()?
            .events_after(history_id, after, limit)
            .await?)
    }

    /// One read transaction keeps the queue and item cut at the same moment.
    pub async fn capture_position(
        &self,
        session: &SessionLogKey,
    ) -> Result<Option<CapturedPosition>, SessionLogReadError> {
        let capture = self.reader()?.capture_position(session).await;
        let capture = capture.map_err(|error| {
            tracing::warn!(
                session_key = session.as_str(),
                detail = error.safe_log_detail(),
                reason = ?error.trouble(),
                "session log capture failed"
            );
            SessionLogReadError::from(error)
        })?;
        if let Some(captured) = &capture
            && !captured.unreadable_request_ids.is_empty()
        {
            tracing::warn!(
                session_key = session.as_str(),
                request_ids = ?captured.unreadable_request_ids,
                "leaving unreadable waiting prompts out of a reader's queue"
            );
        }
        Ok(capture)
    }

    /// Newest pages and follow baselines need the turn at the items' cut.
    pub async fn items_with_turn(
        &self,
        history: &SessionLogHistoryId,
        cut: ItemCut,
        window: PlaceWindow,
        include_open_turn: bool,
    ) -> Result<(Vec<ItemAsOf>, Option<switchboard_session_payloads::TurnId>), SessionLogReadError>
    {
        if include_open_turn {
            Ok(self
                .reader()?
                .items_and_turn_as_of(history, cut, window)
                .await?)
        } else {
            Ok((self.items_as_of(history, cut, window).await?, None))
        }
    }

    /// The items of `history_id` at `cut`, inside `window`.
    pub async fn items_as_of(
        &self,
        history_id: &SessionLogHistoryId,
        cut: ItemCut,
        window: PlaceWindow,
    ) -> Result<Vec<ItemAsOf>, SessionLogReadError> {
        Ok(self.reader()?.items_as_of(history_id, cut, window).await?)
    }

    /// One item of `history_id` as of saved event `as_of`.
    pub async fn item_as_of(
        &self,
        history_id: &SessionLogHistoryId,
        item_id: &str,
        as_of: u64,
    ) -> Result<Option<ItemAsOf>, SessionLogReadError> {
        Ok(self
            .reader()?
            .item_as_of(history_id, item_id, as_of)
            .await?)
    }

    /// Whether `history_id` is one of `session`'s histories, its newest number, and whether it
    /// was replaced. Another session's history reads as unknown.
    pub async fn history_standing(
        &self,
        session: &SessionLogKey,
        history_id: &SessionLogHistoryId,
    ) -> Result<Option<HistoryStanding>, SessionLogReadError> {
        Ok(self.reader()?.history_standing(session, history_id).await?)
    }

    /// Search hits within `scope`, filtered by the scope before `limit` is applied.
    pub async fn search(
        &self,
        words: &str,
        scope: &SearchReadScope,
        limit: u32,
    ) -> Result<Vec<SearchHit>, SessionLogReadError> {
        Ok(self.reader()?.search(words, scope, limit).await?)
    }
}
