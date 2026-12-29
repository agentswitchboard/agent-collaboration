//! Committed reads of the repaired log. No connection escapes to a caller.

use crate::{
    CapturedPosition, HistoryStanding, ItemAsOf, ItemCut, PlaceWindow, SearchHit, SearchReadScope,
    SessionLogCodec, SessionLogHead, SessionLogHistoryId, SessionLogKey, SessionLogStore,
    SessionLogStoreError, StoredSessionLogEvent,
    command_store::capture_position_on,
    pinned_reads,
    schema::A19_LOCK_ALLOWANCE,
    search_index,
    session_log_store::{read_events_after, read_head},
};
use sqlx::{
    Sqlite, SqlitePool,
    pool::PoolConnection,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::{path::Path, time::Duration};

const OPEN_WAITS_AT_SQL: &str = "SELECT private_ref, opened_event_number AS opened_at, turn_id
     FROM approval_waits
     WHERE history_id = ?1 AND closed_event_number IS NULL AND opened_event_number <= ?2
     UNION ALL
     SELECT private_ref, opened_event_number AS opened_at, turn_id
     FROM approval_waits
     WHERE history_id = ?1 AND closed_event_number > ?2 AND opened_event_number <= ?2
     ORDER BY opened_at ASC, private_ref ASC";

const RECENT_SESSIONS: &str = "SELECT session_key FROM session_headers WHERE workspace_id = ? ORDER BY updated_at DESC, session_log_id DESC LIMIT 200";

#[derive(Debug, Eq, PartialEq)]
pub struct OpenApprovalWaitRow {
    pub private_ref: String,
    pub opened_at: u64,
    pub turn_id: Option<switchboard_session_payloads::TurnId>,
}

pub struct SessionLogReader {
    pool: SqlitePool,
    release: SqlitePool,
    codec: SessionLogCodec,
}

async fn open_pool(path: &Path, connections: u32) -> Result<SqlitePool, SessionLogStoreError> {
    // The writer owns file creation, migration and checkpointing. A19 covers
    // brief contention while SQLite opens or closes the file.
    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .create_if_missing(false)
        .busy_timeout(A19_LOCK_ALLOWANCE);
    SqlitePoolOptions::new()
        .max_connections(connections)
        // SQLx requires a timeout. The call's own deadline should expire first.
        .acquire_timeout(Duration::from_secs(3600))
        // No clock-driven recycling or network liveness probe for a local file.
        .max_lifetime(None)
        .idle_timeout(None)
        .test_before_acquire(false)
        .connect_with(options)
        .await
        .map_err(SessionLogStoreError::from_sqlx)
}

impl SessionLogReader {
    pub async fn open(store: &SessionLogStore) -> Result<Self, SessionLogStoreError> {
        let path = &store.connection.path;
        // Each connection costs a thread. Grow on demand to four, then queue.
        let pool = open_pool(path, 4).await?;
        // A release holds other stores' locks. Never queue it behind a page or search.
        let release = open_pool(path, 1).await?;
        Ok(Self {
            pool,
            release,
            codec: store.codec.clone(),
        })
    }

    pub async fn close(&self) {
        tokio::join!(self.pool.close(), self.release.close());
    }

    async fn acquire(&self) -> Result<PoolConnection<Sqlite>, SessionLogStoreError> {
        self.pool
            .acquire()
            .await
            .map_err(SessionLogStoreError::from_sqlx)
    }

    /// Bound the number of exact inventory reads independently of workspace size.
    pub async fn recent_session_keys(
        &self,
        workspace: &workspace_ids::WorkspaceId,
    ) -> Result<Vec<SessionLogKey>, SessionLogStoreError> {
        let keys: Vec<String> = sqlx::query_scalar(RECENT_SESSIONS)
            .bind(workspace.as_str())
            .fetch_all(&mut *self.acquire().await?)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        Ok(keys.into_iter().map(SessionLogKey::new).collect())
    }

    pub async fn saved_head(
        &self,
        session: &SessionLogKey,
    ) -> Result<Option<SessionLogHead>, SessionLogStoreError> {
        read_head(&mut *self.acquire().await?, session).await
    }

    pub async fn release_head(
        &self,
        session: &SessionLogKey,
    ) -> Result<Option<SessionLogHead>, SessionLogStoreError> {
        let mut connection = self
            .release
            .acquire()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        read_head(&mut connection, session).await
    }

    pub async fn capture_position(
        &self,
        session: &SessionLogKey,
    ) -> Result<Option<CapturedPosition>, SessionLogStoreError> {
        let mut snapshot = self
            .pool
            .begin()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        let position = capture_position_on(&mut snapshot, &self.codec, session).await?;
        snapshot
            .commit()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        Ok(position)
    }

    /// Coverage belongs to one history. A replacement between the inbox
    /// observation and this snapshot needs its own events from the beginning.
    pub async fn durable_cut(
        &self,
        session: &SessionLogKey,
        covered_history: Option<&SessionLogHistoryId>,
        after: u64,
    ) -> Result<Option<(SessionLogHead, u64, Vec<StoredSessionLogEvent>)>, SessionLogStoreError>
    {
        let mut snapshot = self
            .pool
            .begin()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        let Some(head) = read_head(&mut snapshot, session).await? else {
            snapshot
                .commit()
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
            return Ok(None);
        };
        let mut events = Vec::new();
        let after = if covered_history.is_some_and(|history| history != &head.history_id) {
            0
        } else {
            after
        };
        let mut cursor = after;
        while cursor < head.newest_event_number {
            let page = read_events_after(&mut snapshot, &self.codec, &head.history_id, cursor, 512)
                .await?;
            let Some(last) = page.last() else { break };
            cursor = last.event_number;
            events.extend(page);
        }
        snapshot
            .commit()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        Ok(Some((head, after, events)))
    }

    /// Open at the pinned event, even if the wait has since closed.
    pub async fn open_waits_at(
        &self,
        history_id: &SessionLogHistoryId,
        as_of: u64,
    ) -> Result<Vec<OpenApprovalWaitRow>, SessionLogStoreError> {
        use sqlx::Row;
        let rows = sqlx::query(OPEN_WAITS_AT_SQL)
            .bind(history_id.as_str())
            .bind(i64::try_from(as_of).unwrap_or(i64::MAX))
            .fetch_all(&self.pool)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        rows.into_iter()
            .map(|row| {
                Ok(OpenApprovalWaitRow {
                    private_ref: row.try_get("private_ref")?,
                    opened_at: crate::session_rows::stored_count(
                        row.try_get("opened_at")?,
                        "opened_at",
                    )?,
                    turn_id: row
                        .try_get::<Option<String>, _>("turn_id")?
                        .map(|id| id.parse())
                        .transpose()
                        .map_err(|_| SessionLogStoreError::InvalidRow("approval_waits.turn_id"))?,
                })
            })
            .collect()
    }

    pub async fn events_after(
        &self,
        history: &SessionLogHistoryId,
        after: u64,
        limit: u32,
    ) -> Result<Vec<StoredSessionLogEvent>, SessionLogStoreError> {
        read_events_after(
            &mut *self.acquire().await?,
            &self.codec,
            history,
            after,
            limit,
        )
        .await
    }

    /// Read the turn boundary and items at the same event in one SQLite snapshot.
    pub async fn items_and_turn_as_of(
        &self,
        history: &SessionLogHistoryId,
        cut: ItemCut,
        window: PlaceWindow,
    ) -> Result<(Vec<ItemAsOf>, Option<switchboard_session_payloads::TurnId>), SessionLogStoreError>
    {
        let mut snapshot = self
            .pool
            .begin()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        let turn = pinned_reads::displayed_open_turn_as_of(
            &mut snapshot,
            &self.codec,
            history,
            cut.event_number,
        )
        .await?;
        let items =
            pinned_reads::items_as_of(&mut snapshot, &self.codec, history, cut, window).await?;
        snapshot
            .commit()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        Ok((items, turn))
    }

    pub async fn items_as_of(
        &self,
        history: &SessionLogHistoryId,
        cut: ItemCut,
        window: PlaceWindow,
    ) -> Result<Vec<ItemAsOf>, SessionLogStoreError> {
        pinned_reads::items_as_of(
            &mut *self.acquire().await?,
            &self.codec,
            history,
            cut,
            window,
        )
        .await
    }

    pub async fn item_as_of(
        &self,
        history: &SessionLogHistoryId,
        item: &str,
        at: u64,
    ) -> Result<Option<ItemAsOf>, SessionLogStoreError> {
        pinned_reads::displayed_item_as_of(
            &mut *self.acquire().await?,
            &self.codec,
            history,
            item,
            at,
        )
        .await
    }

    pub async fn history_standing(
        &self,
        session: &SessionLogKey,
        history: &SessionLogHistoryId,
    ) -> Result<Option<HistoryStanding>, SessionLogStoreError> {
        pinned_reads::history_standing(&mut *self.acquire().await?, session, history).await
    }

    pub async fn search(
        &self,
        words: &str,
        scope: &SearchReadScope,
        limit: u32,
    ) -> Result<Vec<SearchHit>, SessionLogStoreError> {
        search_index::search(&mut *self.acquire().await?, words, scope, limit).await
    }

    /// An item's present projection can be newer than the follow's saved head.
    pub async fn item_open_at(
        &self,
        history: &SessionLogHistoryId,
        item: &str,
        at: u64,
    ) -> Result<bool, SessionLogStoreError> {
        let kind: Option<String> = sqlx::query_scalar(
            "SELECT event_kind FROM session_events WHERE history_id = ? AND item_id = ? \
             AND event_number <= ? AND event_kind IN ('itemOpened','itemFinished','itemCorrected','itemInterrupted') \
             ORDER BY event_number DESC LIMIT 1")
            .bind(history.as_str()).bind(item).bind(i64::try_from(at).unwrap_or(i64::MAX))
            .fetch_optional(&self.pool).await.map_err(SessionLogStoreError::from_sqlx)?;
        Ok(kind.as_deref() == Some("itemOpened"))
    }
}

#[cfg(feature = "test-support")]
impl SessionLogReader {
    /// Hold the SQLite worker at a VM instruction in a real head read.
    pub async fn pause_head_for_test(
        &self,
        session: &SessionLogKey,
        entered: tokio::sync::oneshot::Sender<()>,
        release: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<Option<SessionLogHead>, SessionLogStoreError> {
        let mut connection = self.acquire().await?;
        let mut gate = Some((entered, release));
        connection
            .lock_handle()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?
            .set_progress_handler(1, move || {
                if let Some((entered, release)) = gate.take() {
                    let _ = entered.send(());
                    let _ = release.blocking_recv();
                }
                true
            });
        let result = read_head(&mut connection, session).await;
        connection
            .lock_handle()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?
            .remove_progress_handler();
        result
    }
}

#[cfg(test)]
#[path = "session_log_reader_test.rs"]
mod tests;

#[path = "turn_reply.rs"]
mod turn_reply;

#[cfg(test)]
#[path = "sql_cost_and_upgrade_test.rs"]
mod sql_cost_and_upgrade_test;
