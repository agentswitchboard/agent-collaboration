//! The log's one store: its file, its sessions and histories, and what readers read from it.

use std::path::Path;

use crate::writer_connection::WriterConnection;
use sqlx::Row;
use switchboard_session_payloads::Item;
use workspace_ids::{CentralSessionId, WorkspaceId};

use crate::{
    DraftBounds, SessionLogCodec, SessionLogEventId, SessionLogEventPayload, SessionLogEventRecord,
    SessionLogHistoryId, SessionLogIdMint, SessionLogKey, SessionLogStoreError,
    draft_journal::{DraftText, current_history, item_draft_texts},
    pinned_reads::{self, HistoryStanding, ItemAsOf, PlaceWindow},
    restart_recovery::{self, SessionLogRepairReport},
    schema::{ItemState, SessionLogDurability, WaitLocalState, decode_kind, read_durability},
    search_index::{self, SearchHit, SearchReadScope},
    session_log_commit::{
        self, SaveScope, SessionLogGroupError, SessionLogGroupMember, SessionLogMemberOutcome,
    },
    session_rows::{
        SessionLogSessionInput, SessionRegistrationBinding, bind_registration_in,
        ensure_session_in, insert_history, stored_count, stored_flag,
    },
};

pub(crate) const HEAD_SQL: &str = "SELECT headers.session_log_id, headers.current_history_id, histories.newest_event_number, \
            headers.workspace_id, headers.central_session_id, histories.start_may_be_missing, \
            histories.next_item_place \
     FROM session_headers AS headers \
     JOIN session_histories AS histories ON histories.history_id = headers.current_history_id \
     WHERE headers.session_key = ?";

/// The log file's single writer connection and everything that reads through it.
pub struct SessionLogStore {
    pub(crate) connection: WriterConnection,
    pub(crate) codec: SessionLogCodec,
    pub(crate) ids: SessionLogIdMint,
    pub(crate) draft_bounds: DraftBounds,
    #[cfg(feature = "test-support")]
    pub(crate) probe: Option<crate::session_log_probe::SessionLogProbe>,
    #[cfg(feature = "test-support")]
    lost_answer: Option<LostAnswer>,
}

#[cfg(feature = "test-support")]
enum LostAnswer {
    Armed(std::sync::Arc<std::sync::atomic::AtomicBool>),
    FirstLookup,
}

#[cfg(feature = "test-support")]
fn injected_io_failure() -> SessionLogStoreError {
    SessionLogStoreError::from_sqlx(sqlx::Error::Io(std::io::Error::other(
        "injected receipt failure",
    )))
}

/// A session's current history and newest saved number.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionLogHead {
    pub session_log_id: String,
    pub history_id: SessionLogHistoryId,
    pub newest_event_number: u64,
    pub last_item_place: u64,
    pub workspace_id: Option<WorkspaceId>,
    pub central_session_id: Option<CentralSessionId>,
    pub start_may_be_missing: bool,
}

/// One saved event at its number.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredSessionLogEvent {
    pub event_id: SessionLogEventId,
    pub history_id: SessionLogHistoryId,
    pub event_number: u64,
    pub record: SessionLogEventRecord,
}

/// One item of the readable view at its fixed place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionLogViewRow {
    pub place: u64,
    pub state: ItemState,
    pub latest_event_number: u64,
    pub item: Item,
}

/// One approval wait as the log keeps it (R49).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredApprovalWait {
    pub private_ref: String,
    pub history_id: SessionLogHistoryId,
    pub turn_id: Option<String>,
    pub item_id: Option<String>,
    pub router_run_id: String,
    pub local_state: WaitLocalState,
}

impl SessionLogStore {
    /// Opens or creates the log at `path` with its forced-write settings and schema.
    pub async fn open(path: &Path) -> Result<Self, SessionLogStoreError> {
        Self::open_with_migrator(path, &crate::schema::MIGRATOR).await
    }

    pub(crate) async fn open_with_migrator(
        path: &Path,
        migrator: &sqlx::migrate::Migrator,
    ) -> Result<Self, SessionLogStoreError> {
        Ok(Self {
            connection: WriterConnection::open(path, migrator).await?,
            codec: SessionLogCodec::production(),
            ids: SessionLogIdMint::new(),
            draft_bounds: DraftBounds::default(),
            #[cfg(feature = "test-support")]
            probe: None,
            #[cfg(feature = "test-support")]
            lost_answer: None,
        })
    }

    #[must_use]
    pub fn with_codec(mut self, codec: SessionLogCodec) -> Self {
        self.codec = codec;
        self
    }

    #[must_use]
    pub fn with_draft_bounds(mut self, bounds: DraftBounds) -> Self {
        self.draft_bounds = bounds;
        self
    }

    #[must_use]
    pub fn ids(&self) -> &SessionLogIdMint {
        &self.ids
    }

    /// The durability settings SQLite reports for the writer connection.
    pub async fn durability(&mut self) -> Result<SessionLogDurability, SessionLogStoreError> {
        read_durability(self.connection.get().await?).await
    }

    /// Gives a session its log and first history if it has none, and returns its head.
    pub async fn ensure_session(
        &mut self,
        input: &SessionLogSessionInput,
        at_ms: i64,
    ) -> Result<SessionLogHead, SessionLogStoreError> {
        if let Some(head) = self.head(&input.session_key).await? {
            return Ok(head);
        }
        let mut transaction =
            sqlx::Connection::begin_with(self.connection.get().await?, "BEGIN IMMEDIATE")
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
        ensure_session_in(&mut transaction, &self.ids, input, at_ms).await?;
        transaction
            .commit()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        self.head(&input.session_key)
            .await?
            .ok_or(SessionLogStoreError::InvalidRow("session header"))
    }

    /// Binds Central's registration to the session's header (D43). `workspace_id` is `None`
    /// for a local-only session, which no remote ticket can read.
    pub async fn bind_registration(
        &mut self,
        session_key: &SessionLogKey,
        central_session_id: &CentralSessionId,
        workspace_id: Option<&WorkspaceId>,
        at_ms: i64,
    ) -> Result<bool, SessionLogStoreError> {
        bind_registration_in(
            self.connection.get().await?,
            session_key,
            &SessionRegistrationBinding {
                central_session_id: central_session_id.clone(),
                workspace_id: workspace_id.cloned(),
            },
            at_ms,
        )
        .await
    }

    /// Starts a new history for a session whose history the agent replaced. The old history's
    /// events stay; its search entries are removed in the same save.
    pub async fn replace_history(
        &mut self,
        session_key: &SessionLogKey,
        start_may_be_missing: bool,
        at_ms: i64,
    ) -> Result<SessionLogHistoryId, SessionLogStoreError> {
        let head = self
            .head(session_key)
            .await?
            .ok_or(SessionLogStoreError::InvalidRow("session header"))?;
        let history_id = self.ids.mint_text(at_ms);
        let mut transaction =
            sqlx::Connection::begin_with(self.connection.get().await?, "BEGIN IMMEDIATE")
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
        sqlx::query(
            "UPDATE session_histories SET replaced = 1, updated_at = ? WHERE history_id = ?",
        )
        .bind(at_ms)
        .bind(head.history_id.as_str())
        .execute(&mut *transaction)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        search_index::remove_history_entries(&mut transaction, head.history_id.as_str()).await?;
        insert_history(
            &mut transaction,
            &history_id,
            &head.session_log_id,
            start_may_be_missing,
            at_ms,
        )
        .await?;
        sqlx::query(
            "UPDATE session_headers SET current_history_id = ?, updated_at = ? WHERE session_log_id = ?",
        )
        .bind(&history_id)
        .bind(at_ms)
        .bind(&head.session_log_id)
        .execute(&mut *transaction)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        transaction
            .commit()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        Ok(SessionLogHistoryId::minted(history_id))
    }

    /// Whether a save could take the file's write lock now, without writing anything: the
    /// writer asks this while recording is behind because the file was busy.
    pub async fn probe_writable(&mut self) -> Result<(), SessionLogStoreError> {
        let transaction =
            sqlx::Connection::begin_with(self.connection.get().await?, "BEGIN IMMEDIATE")
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
        transaction
            .rollback()
            .await
            .map_err(SessionLogStoreError::from_sqlx)
    }

    pub async fn head(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<Option<SessionLogHead>, SessionLogStoreError> {
        let row = sqlx::query(HEAD_SQL)
            .bind(session_key.as_str())
            .fetch_optional(self.connection.get().await?)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        row.map(|row| {
            Ok(SessionLogHead {
                session_log_id: row.get(0),
                history_id: SessionLogHistoryId::from_stored(row.get(1))?,
                newest_event_number: stored_count(row.get(2), "newest_event_number")?,
                last_item_place: stored_count(
                    row.try_get("next_item_place")
                        .map_err(|_| SessionLogStoreError::InvalidRow("next_item_place"))?,
                    "next_item_place",
                )?
                .checked_sub(1)
                .ok_or(SessionLogStoreError::InvalidRow("next_item_place"))?,
                workspace_id: row
                    .get::<Option<String>, _>(3)
                    .map(WorkspaceId::try_from)
                    .transpose()
                    .map_err(|_| SessionLogStoreError::InvalidRow("workspace_id"))?,
                central_session_id: row
                    .get::<Option<String>, _>(4)
                    .map(CentralSessionId::try_from)
                    .transpose()
                    .map_err(|_| SessionLogStoreError::InvalidRow("central_session_id"))?,
                start_may_be_missing: stored_flag(row.get(5), "start_may_be_missing")?,
            })
        })
        .transpose()
    }

    /// The session's head now and the last turn its current history started, if any: the idle
    /// state an explicit start names, read fresh (R64). A stored turn id that is not a valid
    /// turn id is an invalid row, never no turn.
    pub async fn current_idle_head(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<
        Option<(SessionLogHead, Option<switchboard_session_payloads::TurnId>)>,
        SessionLogStoreError,
    > {
        let Some(head) = self.head(session_key).await? else {
            return Ok(None);
        };
        let last_turn: Option<String> = sqlx::query_scalar(
            "SELECT turn_id FROM session_turns WHERE history_id = ? \
             ORDER BY turn_row_id DESC LIMIT 1",
        )
        .bind(head.history_id.as_str())
        .fetch_optional(self.connection.get().await?)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        let last_turn = last_turn
            .map(|turn_id| turn_id.parse())
            .transpose()
            .map_err(|_| SessionLogStoreError::InvalidRow("turn_id"))?;
        Ok(Some((head, last_turn)))
    }

    /// The events of a history after `after_number`, in order, at most `limit`.
    pub async fn events_after(
        &mut self,
        history_id: &SessionLogHistoryId,
        after_number: u64,
        limit: u32,
    ) -> Result<Vec<StoredSessionLogEvent>, SessionLogStoreError> {
        let rows = sqlx::query(
            "SELECT event_id, event_number, format_version, encoding, event_kind, request_id, body \
             FROM session_events WHERE history_id = ? AND event_number > ? \
             ORDER BY event_number LIMIT ?",
        )
        .bind(history_id.as_str())
        .bind(i64::try_from(after_number).unwrap_or(i64::MAX))
        .bind(i64::from(limit))
        .fetch_all(self.connection.get().await?)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        rows.into_iter()
            .map(|row| {
                Ok(StoredSessionLogEvent {
                    event_id: SessionLogEventId::from_stored(row.get(0))?,
                    history_id: history_id.clone(),
                    event_number: stored_count(row.get(1), "event_number")?,
                    record: self
                        .codec
                        .decode(row.get(2), row.get(3), row.get(4), row.get(5), row.get(6))
                        .map_err(SessionLogStoreError::Decode)?,
                })
            })
            .collect()
    }

    /// Where an exact event was saved, if it was (R48 reconciliation).
    pub async fn find_event(
        &mut self,
        event_id: &SessionLogEventId,
    ) -> Result<Option<(SessionLogHistoryId, u64)>, SessionLogStoreError> {
        #[cfg(feature = "test-support")]
        if matches!(self.lost_answer, Some(LostAnswer::FirstLookup)) {
            self.lost_answer = None;
            return Err(injected_io_failure());
        }
        let row =
            sqlx::query("SELECT history_id, event_number FROM session_events WHERE event_id = ?")
                .bind(event_id.as_str())
                .fetch_optional(self.connection.get().await?)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
        row.map(|row| {
            Ok((
                SessionLogHistoryId::from_stored(row.get(0))?,
                stored_count(row.get(1), "event_number")?,
            ))
        })
        .transpose()
    }

    /// The kept view of a history, in place order (R35).
    pub async fn view(
        &mut self,
        history_id: &SessionLogHistoryId,
    ) -> Result<Vec<SessionLogViewRow>, SessionLogStoreError> {
        let rows = sqlx::query(
            "SELECT items.place, items.item_state, events.event_number, events.format_version, \
                    events.encoding, events.event_kind, events.request_id, events.body \
             FROM session_items AS items \
             JOIN session_events AS events ON events.event_id = items.latest_event_id \
             WHERE items.history_id = ? ORDER BY items.place, items.item_id",
        )
        .bind(history_id.as_str())
        .fetch_all(self.connection.get().await?)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        rows.into_iter()
            .map(|row| {
                let record = self
                    .codec
                    .decode(row.get(3), row.get(4), row.get(5), row.get(6), row.get(7))
                    .map_err(SessionLogStoreError::Decode)?;
                let item =
                    record
                        .payload
                        .item()
                        .cloned()
                        .ok_or(SessionLogStoreError::InvalidRow(
                            "view row event has no item",
                        ))?;
                Ok(SessionLogViewRow {
                    place: stored_count(row.get(0), "place")?,
                    state: decode_kind(row.get(1))?,
                    latest_event_number: stored_count(row.get(2), "event_number")?,
                    item,
                })
            })
            .collect()
    }

    /// The view as rebuilt from the history's events alone, from the first event (R35).
    pub async fn rebuild_view_from_log(
        &mut self,
        history_id: &SessionLogHistoryId,
    ) -> Result<Vec<SessionLogViewRow>, SessionLogStoreError> {
        let mut rows: std::collections::BTreeMap<String, SessionLogViewRow> =
            std::collections::BTreeMap::new();
        let mut after = 0;
        loop {
            let page = self.events_after(history_id, after, 512).await?;
            let Some(last) = page.last() else { break };
            after = last.event_number;
            for event in page {
                let state = match &event.record.payload {
                    SessionLogEventPayload::ItemOpened { .. } => ItemState::Open,
                    SessionLogEventPayload::ItemFinished { .. }
                    | SessionLogEventPayload::ItemCorrected { .. } => ItemState::Finished,
                    SessionLogEventPayload::ItemInterrupted { .. } => ItemState::Interrupted,
                    _ => continue,
                };
                if let Some(item) = event.record.payload.item() {
                    rows.insert(
                        item.id.as_str().to_owned(),
                        SessionLogViewRow {
                            place: item.order.get(),
                            state,
                            latest_event_number: event.event_number,
                            item: item.clone(),
                        },
                    );
                }
            }
        }
        let mut rebuilt: Vec<SessionLogViewRow> = rows.into_values().collect();
        rebuilt.sort_by(|left, right| {
            (left.place, left.item.id.as_str()).cmp(&(right.place, right.item.id.as_str()))
        });
        Ok(rebuilt)
    }

    /// The text so far of each open part of one item.
    pub async fn draft_texts(
        &mut self,
        session_key: &SessionLogKey,
        item_id: &str,
    ) -> Result<Vec<DraftText>, SessionLogStoreError> {
        let Some(history_id) = current_history(self.connection.get().await?, session_key).await?
        else {
            return Ok(Vec::new());
        };
        item_draft_texts(self.connection.get().await?, &history_id, item_id).await
    }

    /// How many draft rows the log holds, across every journal.
    pub async fn draft_row_count(&mut self) -> Result<u64, SessionLogStoreError> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_drafts")
            .fetch_one(self.connection.get().await?)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        stored_count(count, "draft count")
    }

    pub async fn search(
        &mut self,
        query: &str,
        scope: &SearchReadScope,
        limit: u32,
    ) -> Result<Vec<SearchHit>, SessionLogStoreError> {
        search_index::search(self.connection.get().await?, query, scope, limit).await
    }

    /// The items of `history_id` at `cut`, inside `window` (R52).
    pub async fn items_as_of(
        &mut self,
        history_id: &SessionLogHistoryId,
        cut: crate::ItemCut,
        window: PlaceWindow,
    ) -> Result<Vec<ItemAsOf>, SessionLogStoreError> {
        pinned_reads::items_as_of(
            self.connection.get().await?,
            &self.codec,
            history_id,
            cut,
            window,
        )
        .await
    }

    /// One item of `history_id` as of saved event `as_of`.
    pub async fn item_as_of(
        &mut self,
        history_id: &SessionLogHistoryId,
        item_id: &str,
        as_of: u64,
    ) -> Result<Option<ItemAsOf>, SessionLogStoreError> {
        pinned_reads::item_as_of(
            self.connection.get().await?,
            &self.codec,
            history_id,
            item_id,
            as_of,
        )
        .await
    }

    /// Whether `history_id` is one of `session_key`'s histories, its newest number, and whether
    /// it was replaced. Another session's history reads as unknown.
    pub async fn history_standing(
        &mut self,
        session_key: &SessionLogKey,
        history_id: &SessionLogHistoryId,
    ) -> Result<Option<HistoryStanding>, SessionLogStoreError> {
        pinned_reads::history_standing(self.connection.get().await?, session_key, history_id).await
    }

    /// The session an approval wait was opened in, if the log keeps it.
    pub async fn wait_session(
        &mut self,
        private_ref: &str,
    ) -> Result<Option<SessionLogKey>, SessionLogStoreError> {
        let key: Option<String> = sqlx::query_scalar(
            "SELECT headers.session_key FROM approval_waits AS waits \
             JOIN session_histories AS histories ON histories.history_id = waits.history_id \
             JOIN session_headers AS headers ON headers.session_log_id = histories.session_log_id \
             WHERE waits.private_ref = ?",
        )
        .bind(private_ref)
        .fetch_optional(self.connection.get().await?)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        Ok(key.map(SessionLogKey::new))
    }

    /// Every approval wait the log keeps, oldest first.
    pub async fn approval_waits(
        &mut self,
    ) -> Result<Vec<StoredApprovalWait>, SessionLogStoreError> {
        let rows = sqlx::query(
            "SELECT private_ref, history_id, turn_id, item_id, router_run_id, local_state \
             FROM approval_waits ORDER BY wait_row_id",
        )
        .fetch_all(self.connection.get().await?)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        rows.into_iter()
            .map(|row| {
                Ok(StoredApprovalWait {
                    private_ref: row.get(0),
                    history_id: SessionLogHistoryId::from_stored(row.get(1))?,
                    turn_id: row.get(2),
                    item_id: row.get(3),
                    router_run_id: row.get(4),
                    local_state: decode_kind(row.get(5))?,
                })
            })
            .collect()
    }

    /// Saves one sealed group in one forced transaction.
    pub async fn commit_group(
        &mut self,
        members: &[SessionLogGroupMember],
        at_ms: i64,
    ) -> Result<Vec<SessionLogMemberOutcome>, SessionLogGroupError> {
        let scope = self
            .save_scope()
            .await
            .map_err(SessionLogGroupError::NotSaved)?;
        let outcomes = session_log_commit::commit_group(scope, members, at_ms).await?;
        #[cfg(feature = "test-support")]
        if let Some(LostAnswer::Armed(trigger)) = &self.lost_answer
            && outcomes
                .iter()
                .any(|o| matches!(o, SessionLogMemberOutcome::EventsSaved { .. }))
            && trigger.swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            self.lost_answer = Some(LostAnswer::FirstLookup);
            return Err(SessionLogGroupError::Uncertain(injected_io_failure()));
        }
        Ok(outcomes)
    }

    /// Once armed, lose one committed event group's answer and its first event lookup.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn with_lost_answer_for_test(
        mut self,
        trigger: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        self.lost_answer = Some(LostAnswer::Armed(trigger));
        self
    }

    /// Closes every open turn, item and approval wait, one history per forced save.
    pub async fn repair_open_work(
        &mut self,
        at_ms: i64,
    ) -> Result<SessionLogRepairReport, SessionLogStoreError> {
        let scope = self.save_scope().await?;
        restart_recovery::repair_open_work(scope, at_ms).await
    }

    /// Test support: caps the file at `max_pages` pages on the writer connection, so a save
    /// that needs more meets a full store as a full disk would (V25).
    #[cfg(feature = "test-support")]
    pub async fn cap_file_pages(&mut self, max_pages: u32) -> Result<(), SessionLogStoreError> {
        self.connection.cap_file_pages(max_pages).await
    }

    /// Test support: closes the writer connection and waits until SQLite has released the
    /// file, its closing checkpoint included, as a stopped Router's file is released before
    /// the next run opens it. A connection merely dropped closes later, on its own thread.
    #[cfg(feature = "test-support")]
    pub async fn close(self) -> Result<(), SessionLogStoreError> {
        self.connection.close().await
    }

    /// Test support, V36's sensitivity control only: turns forcing off on the writer
    /// connection (`synchronous = OFF`, `fullfsync = 0`), so every later commit completes
    /// without a forced write, as a wrong build's would. Production never calls it.
    #[cfg(feature = "test-support")]
    pub async fn stop_forcing_commits(&mut self) -> Result<(), SessionLogStoreError> {
        for pragma in ["PRAGMA synchronous = OFF", "PRAGMA fullfsync = 0"] {
            sqlx::query(pragma)
                .execute(self.connection.get().await?)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
        }
        Ok(())
    }

    /// Installs the probe every later save calls at its fault points.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn with_probe(mut self, probe: crate::session_log_probe::SessionLogProbe) -> Self {
        self.probe = Some(probe);
        self
    }

    async fn save_scope(&mut self) -> Result<SaveScope<'_>, SessionLogStoreError> {
        Ok(SaveScope {
            connection: self.connection.get().await?,
            codec: &self.codec,
            ids: &self.ids,
            draft_bounds: self.draft_bounds,
            #[cfg(feature = "test-support")]
            probe: self.probe.as_ref(),
        })
    }
}
