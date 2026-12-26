//! The writer's reads: heads, saved events, the durable cut, and the pinned and search reads
//! (R52, R53, R55). Each read waits for startup repair and goes through the log's one
//! connection, between forced saves.

use switchboard_session_log::{
    CapturedPosition, HistoryStanding, ItemAsOf, ItemCut, PlaceWindow, SearchHit, SearchReadScope,
    SessionLogHead, SessionLogHistoryId, SessionLogKey, StoredSessionLogEvent,
};

use super::{SessionLogDurableCut, SessionLogReadError, SessionLogWriter};

impl SessionLogWriter {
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
        self.check_ready()?;
        let mut store = self.store.lock().await;
        let Some(head) = store.head(session).await? else {
            return Ok(None);
        };
        let mut events = Vec::new();
        let mut cursor = after;
        while cursor < head.newest_event_number {
            let page = store.events_after(&head.history_id, cursor, 512).await?;
            let Some(last) = page.last() else { break };
            cursor = last.event_number;
            events.extend(page);
        }
        Ok(Some(SessionLogDurableCut {
            history_id: head.history_id,
            events_after: after,
            durable_end: head.newest_event_number,
            events,
        }))
    }

    /// The saved events of a history after `after`, in order, at most `limit`.
    pub async fn events_after(
        &self,
        history_id: &SessionLogHistoryId,
        after: u64,
        limit: u32,
    ) -> Result<Vec<StoredSessionLogEvent>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .events_after(history_id, after, limit)
            .await?)
    }

    /// Every save holds this lock through commit, so the event number, last item place
    /// and waiting queue describe the same moment.
    pub async fn capture_position(
        &self,
        session: &SessionLogKey,
    ) -> Result<Option<CapturedPosition>, SessionLogReadError> {
        self.check_ready()?;
        let capture = self.store.lock().await.capture_position(session).await;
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

    /// The items of `history_id` at `cut`, inside `window`.
    pub async fn items_as_of(
        &self,
        history_id: &SessionLogHistoryId,
        cut: ItemCut,
        window: PlaceWindow,
    ) -> Result<Vec<ItemAsOf>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .items_as_of(history_id, cut, window)
            .await?)
    }

    /// One item of `history_id` as of saved event `as_of`.
    pub async fn item_as_of(
        &self,
        history_id: &SessionLogHistoryId,
        item_id: &str,
        as_of: u64,
    ) -> Result<Option<ItemAsOf>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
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
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .history_standing(session, history_id)
            .await?)
    }

    /// Search hits within `scope`, filtered by the scope before `limit` is applied.
    pub async fn search(
        &self,
        words: &str,
        scope: &SearchReadScope,
        limit: u32,
    ) -> Result<Vec<SearchHit>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self.store.lock().await.search(words, scope, limit).await?)
    }
}
