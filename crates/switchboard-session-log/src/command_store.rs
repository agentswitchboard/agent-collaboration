//! The store's command reads and body writes (M19, R60, R62, R72, R75, R78, R79). Every read
//! goes through the log's one connection between forced saves.

use sqlx::{Row, sqlite::SqliteRow};
use switchboard_session_payloads::{
    BodyBlobId, CommandReceiptState, CommandRefusalCode, ItemId, TurnId,
};

use crate::{
    CapturedPosition, ItemCut, MAX_WAITING_ENTRIES, SessionLogEventPayload, SessionLogHistoryId,
    SessionLogKey, SessionLogStore, SessionLogStoreError,
    body_blobs::{self, BodyBlobInput, BodyBlobRead},
    command_events::{
        AdmittedPart, CommandEvent, CommandReceipt, PromptVerb, ReceiptAction, WaitingState,
    },
    command_projection::{decode_state, sender_last_sequence, stored_state},
    session_rows::{stored_count, stored_flag},
    waiting_list::{WaitingEntry, WaitingList},
};

/// One request's standing as the receipt index keeps it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredReceipt {
    pub request_id: String,
    pub sender_person_id: String,
    /// `None` for a retired request id, which names no content.
    pub content_sha256: Option<String>,
    pub state: CommandReceiptState,
    /// The first receipt event's number.
    pub receipt_event_number: u64,
    /// The newest receipt event's number.
    pub latest_event_number: u64,
    pub turn_id: Option<String>,
    pub refusal: Option<CommandRefusalCode>,
}

/// A prompt the agent took that no agent output has yet been seen answering (R62): its
/// receipt reads `placed`. Read from its own receipt and placement events, so a Router that
/// restarted awaits its answer again.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlacedUnseenPrompt {
    pub request_id: String,
    /// The verb it was admitted with; a steer names the turn it was sent into.
    pub verb: PromptVerb,
    /// The turn the agent took it into.
    pub turn_id: TurnId,
    /// The id of the user message it became.
    pub user_item_id: ItemId,
}

/// The current queue, including capacity reserved by unreadable rows. Only
/// `entries` can be addressed or dispatched.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct WaitingPrompts {
    pub entries: Vec<WaitingEntry>,
    pub unreadable_request_ids: Vec<String>,
    pub unreadable_bytes: usize,
    pub has_paused: bool,
    pub has_queued: bool,
}

impl WaitingPrompts {
    #[must_use]
    pub fn entry_count(&self) -> usize {
        self.entries.len() + self.unreadable_request_ids.len()
    }
}

const WAITING_ROWS: &str = "SELECT waiting.request_id, waiting.queue_order, waiting.entry_version, waiting.paused, \
    events.event_number, events.format_version, events.encoding, events.event_kind, \
    events.request_id AS event_request_id, events.body, \
    COALESCE(length(CAST(events.body AS BLOB)), 0) AS stored_bytes \
    FROM session_waiting_prompts AS waiting \
    LEFT JOIN session_events AS events ON events.event_id = waiting.queued_event_id";

/// A damaged event may have referred to a much larger paste. Its stored
/// byte length is the fallback charge. A missing event still costs a slot
/// but has no stored bytes to charge.
fn stored_event_bytes(row: &SqliteRow) -> Result<usize, SessionLogStoreError> {
    usize::try_from(
        row.try_get::<i64, _>("stored_bytes")
            .map_err(SessionLogStoreError::from_sqlx)?,
    )
    .map_err(|_| SessionLogStoreError::InvalidRow("stored_bytes"))
}

/// Why a waiting row gave no entry.
enum WaitingRowFault {
    /// This row, or the event it names, does not hold a waiting prompt. The others may.
    Damaged,
    /// The read itself failed, so it says nothing about any row.
    Read(SessionLogStoreError),
}

/// One column of a waiting row. Only a value of the wrong kind is that row's damage.
fn waiting_column<'row, Value>(row: &'row SqliteRow, name: &str) -> Result<Value, WaitingRowFault>
where
    Value: sqlx::Decode<'row, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>,
{
    row.try_get(name).map_err(|error| match error {
        sqlx::Error::ColumnDecode { .. } => WaitingRowFault::Damaged,
        error => WaitingRowFault::Read(SessionLogStoreError::from_sqlx(error)),
    })
}

/// The id a damaged row is reported by, whatever its column holds.
fn damaged_request_id(row: &SqliteRow) -> Result<String, SessionLogStoreError> {
    row.try_get_unchecked::<Vec<u8>, _>("request_id")
        .map(|id| String::from_utf8_lossy(&id).into_owned())
        .map_err(SessionLogStoreError::from_sqlx)
}

// A replacement keeps the previous history's waiting rows. A missing referenced event
// is corruption, so keep its row: the capture leaves it out and reports it.
pub(crate) const CAPTURE_WAITING_SQL: &str = "SELECT waiting.request_id, waiting.queue_order, waiting.entry_version, waiting.paused, \
            events.event_number, events.format_version, events.encoding, events.event_kind, \
            events.request_id AS event_request_id, events.body \
     FROM session_waiting_prompts AS waiting \
     LEFT JOIN session_events AS events ON events.event_id = waiting.queued_event_id \
     WHERE waiting.session_log_id = ? AND (events.history_id = ? OR events.event_id IS NULL) \
     ORDER BY waiting.queue_order LIMIT ?";

const PAGE: u32 = 512;

pub(crate) const WAITING_PROMPTS_FOLD_SQL: &str = "SELECT event_number, format_version, encoding, event_kind, request_id, body \
    FROM session_events WHERE history_id = ? AND event_number > ? AND event_number <= ? \
    AND event_kind = 'command' ORDER BY event_number LIMIT ?";

/// The bytes one waiting prompt's parts hold: a part kept by reference counts its whole body,
/// not its preview, so the waiting caps bound what the list really keeps (R66, A20).
fn waiting_part_bytes(parts: &[AdmittedPart]) -> usize {
    parts
        .iter()
        .map(|part| match part {
            AdmittedPart::Text { text } => text.len(),
            AdmittedPart::ByReference { body_ref, .. } => {
                usize::try_from(body_ref.full_bytes.get()).unwrap_or(usize::MAX)
            }
        })
        .fold(0, usize::saturating_add)
}

pub(crate) const ARCHIVED_SQL: &str = "SELECT request_id FROM session_command_receipts INDEXED BY completed_archive WHERE session_log_id=? AND archive_request=1 AND receipt_state='ended'";

impl SessionLogStore {
    pub async fn completed_archive(
        &mut self,
        log_id: &str,
    ) -> Result<Option<String>, SessionLogStoreError> {
        sqlx::query_scalar(ARCHIVED_SQL)
            .bind(log_id)
            .fetch_optional(self.connection.get().await?)
            .await
            .map_err(SessionLogStoreError::from_sqlx)
    }

    /// Flushes one body in its own forced save, before any receipt names it (R78). `false`
    /// when the session has no log.
    pub async fn write_body_blob(
        &mut self,
        input: &BodyBlobInput,
        at_ms: i64,
    ) -> Result<bool, SessionLogStoreError> {
        let mut transaction =
            sqlx::Connection::begin_with(self.connection.get().await?, "BEGIN IMMEDIATE")
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
        let written = body_blobs::insert_body(&mut transaction, input, at_ms).await?;
        transaction
            .commit()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        Ok(written)
    }

    /// Releases a body after the event recording its prompt's end was flushed (R78).
    pub async fn release_body_blob(
        &mut self,
        blob_id: &BodyBlobId,
        at_ms: i64,
    ) -> Result<(), SessionLogStoreError> {
        let mut transaction =
            sqlx::Connection::begin_with(self.connection.get().await?, "BEGIN IMMEDIATE")
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
        body_blobs::release_body(&mut transaction, blob_id, at_ms).await?;
        transaction
            .commit()
            .await
            .map_err(SessionLogStoreError::from_sqlx)
    }

    /// A range of a session's body, or the whole when `max_bytes` is `None`.
    pub async fn read_body_blob(
        &mut self,
        session_key: &SessionLogKey,
        blob_id: &BodyBlobId,
        offset: u64,
        max_bytes: Option<u64>,
    ) -> Result<BodyBlobRead, SessionLogStoreError> {
        body_blobs::read_body(
            self.connection.get().await?,
            session_key,
            blob_id,
            offset,
            max_bytes,
        )
        .await
    }

    /// A request's standing in a session, if it is on record.
    pub async fn receipt(
        &mut self,
        session_key: &SessionLogKey,
        request_id: &str,
    ) -> Result<Option<StoredReceipt>, SessionLogStoreError> {
        let row = sqlx::query(RECEIPT_SQL)
            .bind(session_key.as_str())
            .bind(request_id)
            .fetch_optional(self.connection.get().await?)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        row.map(|row| {
            let refusal: Option<String> = row.get(7);
            Ok(StoredReceipt {
                request_id: row.get(0),
                sender_person_id: row.get(1),
                content_sha256: row.get(2),
                state: decode_state(&row.get::<String, _>(3))?,
                receipt_event_number: stored_count(row.get(4), "event_number")?,
                latest_event_number: stored_count(row.get(5), "event_number")?,
                turn_id: row.get(6),
                refusal: refusal
                    .map(|code| {
                        serde_json::from_value(serde_json::Value::String(code))
                            .map_err(|_| SessionLogStoreError::InvalidRow("refusal_code"))
                    })
                    .transpose()?,
            })
        })
        .transpose()
    }

    /// Every event of the session's current history caused by `request_id`, in order: the
    /// saved answer to a repeat is read from these (R60).
    pub async fn request_events(
        &mut self,
        session_key: &SessionLogKey,
        request_id: &str,
    ) -> Result<Vec<crate::StoredSessionLogEvent>, SessionLogStoreError> {
        let Some(head) = self.head(session_key).await? else {
            return Ok(Vec::new());
        };
        // Without + SQLite reads the whole history in order instead of using session_events_by_request.
        let rows = sqlx::query(
            "SELECT event_id, event_number, format_version, encoding, event_kind, request_id, body \
             FROM session_events WHERE history_id = ? AND request_id = ? ORDER BY +event_number",
        )
        .bind(head.history_id.as_str())
        .bind(request_id)
        .fetch_all(self.connection.get().await?)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        rows.into_iter()
            .map(|row| {
                Ok(crate::StoredSessionLogEvent {
                    event_id: crate::SessionLogEventId::from_stored(row.get(0))?,
                    history_id: head.history_id.clone(),
                    event_number: stored_count(row.get(1), "event_number")?,
                    record: self
                        .codec
                        .decode(row.get(2), row.get(3), row.get(4), row.get(5), row.get(6))
                        .map_err(SessionLogStoreError::Decode)?,
                })
            })
            .collect()
    }

    /// Every prompt of the session's current history whose receipt reads `placed`, in the
    /// order they were placed (R62). A placed receipt's newest event is its placement, so the
    /// turn and user message come from that event and the verb from the receipt that opened it.
    pub async fn placed_unseen_prompts(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<Vec<PlacedUnseenPrompt>, SessionLogStoreError> {
        let rows = sqlx::query(PLACEMENTS_SQL)
            .bind(session_key.as_str())
            .bind(stored_state(CommandReceiptState::Placed))
            .fetch_all(self.connection.get().await?)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        rows.into_iter()
            .map(|row| {
                let request_id: String = row.get(0);
                let opened = self
                    .codec
                    .decode(
                        row.get(1),
                        row.get(2),
                        row.get(3),
                        request_id.clone(),
                        row.get(4),
                    )
                    .map_err(SessionLogStoreError::Decode)?;
                let placed = self
                    .codec
                    .decode(
                        row.get(5),
                        row.get(6),
                        row.get(7),
                        request_id.clone(),
                        row.get(8),
                    )
                    .map_err(SessionLogStoreError::Decode)?;
                let SessionLogEventPayload::Command {
                    command:
                        CommandEvent::Received { receipt } | CommandEvent::Queued { receipt, .. },
                } = opened.payload
                else {
                    return Err(SessionLogStoreError::InvalidRow("placed prompt's receipt"));
                };
                let CommandReceipt {
                    action: ReceiptAction::Prompt { prompt },
                    ..
                } = receipt
                else {
                    return Err(SessionLogStoreError::InvalidRow("placed prompt's action"));
                };
                let SessionLogEventPayload::Command {
                    command: CommandEvent::Placed { turn_id, item_id },
                } = placed.payload
                else {
                    return Err(SessionLogStoreError::InvalidRow(
                        "placed prompt's placement",
                    ));
                };
                Ok(PlacedUnseenPrompt {
                    request_id,
                    verb: prompt.verb,
                    turn_id,
                    user_item_id: item_id,
                })
            })
            .collect()
    }

    /// Every session whose current history holds a prompt the agent took into a turn and no
    /// output has yet been seen answering (R62), so a Router that restarted watches its agent
    /// output again without waiting to be asked about the session.
    pub async fn sessions_with_placed_prompts(
        &mut self,
    ) -> Result<Vec<SessionLogKey>, SessionLogStoreError> {
        let keys: Vec<String> = sqlx::query_scalar(RECOVERY_SQL)
            .bind(stored_state(CommandReceiptState::Placed))
            .fetch_all(self.connection.get().await?)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        Ok(keys.into_iter().map(SessionLogKey::new).collect())
    }

    /// The next fixed place an item may be given in the session's current history.
    pub async fn next_item_place(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<Option<u64>, SessionLogStoreError> {
        let place: Option<i64> = sqlx::query_scalar(
            "SELECT histories.next_item_place FROM session_headers AS headers \
             JOIN session_histories AS histories ON histories.history_id = headers.current_history_id \
             WHERE headers.session_key = ?",
        )
        .bind(session_key.as_str())
        .fetch_optional(self.connection.get().await?)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        place
            .map(|place| stored_count(place, "next_item_place"))
            .transpose()
    }

    /// The session's waiting list now, from its index, first in first out (R66).
    pub async fn waiting_prompts(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<WaitingPrompts, SessionLogStoreError> {
        let mut query = sqlx::QueryBuilder::new(WAITING_ROWS);
        let rows = query
            .push(" JOIN session_headers AS headers ON headers.session_log_id = waiting.session_log_id WHERE headers.session_key = ")
            .push_bind(session_key.as_str())
            .push(" ORDER BY waiting.queue_order")
            .build()
            .fetch_all(self.connection.get().await?)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        let mut waiting = WaitingPrompts::default();
        for row in rows {
            let paused = row.try_get::<i64, _>("paused").ok();
            waiting.has_paused |= paused != Some(0);
            waiting.has_queued |= paused == Some(0);
            match self.waiting_entry(&row) {
                Ok(entry) => waiting.entries.push(entry),
                Err(WaitingRowFault::Damaged) => {
                    waiting
                        .unreadable_request_ids
                        .push(damaged_request_id(&row)?);
                    waiting.unreadable_bytes = waiting
                        .unreadable_bytes
                        .saturating_add(stored_event_bytes(&row)?);
                }
                Err(WaitingRowFault::Read(error)) => return Err(error),
            }
        }
        Ok(waiting)
    }

    /// The one decoder of a waiting row, by column name: the row and the event it names must
    /// agree on the request and its place.
    fn waiting_entry(&self, row: &SqliteRow) -> Result<WaitingEntry, WaitingRowFault> {
        use WaitingRowFault::Damaged;
        let request_id: String = waiting_column(row, "request_id")?;
        if waiting_column::<&str>(row, "event_request_id")? != request_id {
            return Err(Damaged);
        }
        let record = self
            .codec
            .decode(
                waiting_column(row, "format_version")?,
                waiting_column(row, "encoding")?,
                waiting_column(row, "event_kind")?,
                request_id.clone(),
                waiting_column(row, "body")?,
            )
            .map_err(|_| Damaged)?;
        let SessionLogEventPayload::Command {
            command:
                CommandEvent::Queued {
                    receipt:
                        CommandReceipt {
                            action: ReceiptAction::Prompt { prompt },
                            ..
                        },
                    authority,
                    queue_order,
                    ..
                },
        } = record.payload
        else {
            return Err(Damaged);
        };
        let order =
            u32::try_from(waiting_column::<i64>(row, "queue_order")?).map_err(|_| Damaged)?;
        let version =
            u32::try_from(waiting_column::<i64>(row, "entry_version")?).map_err(|_| Damaged)?;
        if order == 0 || order != queue_order || version == 0 {
            return Err(Damaged);
        }
        let paused = stored_flag(waiting_column(row, "paused")?, "paused").map_err(|_| Damaged)?;
        Ok(WaitingEntry {
            request_id: request_id.parse().map_err(|_| Damaged)?,
            order,
            version,
            state: if paused {
                WaitingState::Paused
            } else {
                WaitingState::Queued
            },
            prompt,
            authority,
            queued_event_number: stored_count(waiting_column(row, "event_number")?, "event_number")
                .map_err(|_| Damaged)?,
        })
    }

    /// The newest cut and its FIFO queue. The writer holds the store across both reads. One
    /// damaged row is left out and named, so it never closes the session to its readers.
    pub async fn capture_position(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<Option<CapturedPosition>, SessionLogStoreError> {
        let Some(head) = self.head(session_key).await? else {
            return Ok(None);
        };
        let rows = sqlx::query(CAPTURE_WAITING_SQL)
            .bind(&head.session_log_id)
            .bind(head.history_id.as_str())
            .bind(
                i64::try_from(MAX_WAITING_ENTRIES + 1)
                    .map_err(|_| SessionLogStoreError::InvalidRow("waiting limit"))?,
            )
            .fetch_all(self.connection.get().await?)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        if rows.len() > MAX_WAITING_ENTRIES {
            return Err(SessionLogStoreError::InvalidRow("waiting count"));
        }
        let mut waiting = Vec::with_capacity(rows.len());
        let mut unreadable_request_ids = Vec::new();
        let mut previous = 0;
        for row in &rows {
            match self.waiting_entry(row) {
                Ok(entry)
                    if entry.order > previous
                        && (1..=head.newest_event_number).contains(&entry.queued_event_number) =>
                {
                    previous = entry.order;
                    waiting.push(entry);
                }
                Ok(_) | Err(WaitingRowFault::Damaged) => {
                    unreadable_request_ids.push(damaged_request_id(row)?);
                }
                Err(WaitingRowFault::Read(error)) => return Err(error),
            }
        }
        Ok(Some(CapturedPosition {
            history_id: head.history_id,
            cut: ItemCut {
                event_number: head.newest_event_number,
                last_item_place: head.last_item_place,
            },
            waiting,
            unreadable_request_ids,
        }))
    }

    /// Rebuild independently of the waiting index for parity checks.
    pub(crate) async fn fold_waiting_prompts(
        &mut self,
        history_id: &SessionLogHistoryId,
        as_of: u64,
    ) -> Result<Vec<WaitingEntry>, SessionLogStoreError> {
        let mut list = WaitingList::default();
        let mut after = 0;
        while after < as_of {
            let rows = sqlx::query(WAITING_PROMPTS_FOLD_SQL)
                .bind(history_id.as_str())
                .bind(i64::try_from(after).unwrap_or(i64::MAX))
                .bind(i64::try_from(as_of).unwrap_or(i64::MAX))
                .bind(i64::from(PAGE))
                .fetch_all(self.connection.get().await?)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
            let Some(last) = rows.last() else { break };
            after = stored_count(last.get(0), "event_number")?;
            for row in rows {
                let number = stored_count(row.get(0), "event_number")?;
                let request_id: String = row.get(4);
                let record = self
                    .codec
                    .decode(
                        row.get(1),
                        row.get(2),
                        row.get(3),
                        request_id.clone(),
                        row.get(5),
                    )
                    .map_err(SessionLogStoreError::Decode)?;
                if let SessionLogEventPayload::Command { command } = &record.payload {
                    list.apply(&request_id, number, command);
                }
            }
        }
        Ok(list.entries())
    }

    /// The session's waiting list rebuilt from its current history's receipt events alone.
    pub async fn rebuild_waiting_prompts_from_log(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<Vec<WaitingEntry>, SessionLogStoreError> {
        let Some(head) = self.head(session_key).await? else {
            return Ok(Vec::new());
        };
        self.fold_waiting_prompts(&head.history_id, head.newest_event_number)
            .await
    }

    /// Charge unreadable entries by the size of their stored event.
    pub async fn total_waiting_bytes(&mut self) -> Result<usize, SessionLogStoreError> {
        let rows = sqlx::query(WAITING_ROWS)
            .fetch_all(self.connection.get().await?)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        let mut total = 0usize;
        for row in rows {
            let bytes = match self.waiting_entry(&row) {
                Ok(entry) => waiting_part_bytes(&entry.prompt.parts),
                Err(WaitingRowFault::Damaged) => stored_event_bytes(&row)?,
                Err(WaitingRowFault::Read(error)) => return Err(error),
            };
            total = total.saturating_add(bytes);
        }
        Ok(total)
    }

    /// The next FIFO place for a new waiting entry in the session.
    pub async fn next_queue_order(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<u32, SessionLogStoreError> {
        let newest: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(waiting.queue_order) FROM session_waiting_prompts AS waiting \
             JOIN session_headers AS headers ON headers.session_log_id = waiting.session_log_id \
             WHERE headers.session_key = ? AND waiting.queue_order BETWEEN 1 AND 4294967295",
        )
        .bind(session_key.as_str())
        .fetch_one(self.connection.get().await?)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        let newest = u32::try_from(newest.unwrap_or(0))
            .map_err(|_| SessionLogStoreError::InvalidRow("queue_order"))?;
        Ok(newest.saturating_add(1))
    }

    /// The sender's last admitted prompt sequence in the session, 0 before the first (R69).
    pub async fn sender_last_sequence(
        &mut self,
        session_key: &SessionLogKey,
        sender: &str,
    ) -> Result<u64, SessionLogStoreError> {
        let session_log_id: Option<String> =
            sqlx::query_scalar("SELECT session_log_id FROM session_headers WHERE session_key = ?")
                .bind(session_key.as_str())
                .fetch_optional(self.connection.get().await?)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
        match session_log_id {
            Some(id) => sender_last_sequence(self.connection.get().await?, &id, sender).await,
            None => Ok(0),
        }
    }
}

pub(crate) const RECEIPT_SQL: &str = "SELECT receipts.request_id, receipts.sender_person_id, receipts.content_sha256, \
                    receipts.receipt_state, first.event_number, latest.event_number, \
                    receipts.turn_id, receipts.refusal_code \
             FROM session_command_receipts AS receipts \
             JOIN session_headers AS headers ON headers.session_log_id = receipts.session_log_id \
             JOIN session_events AS first ON first.event_id = receipts.receipt_event_id \
             JOIN session_events AS latest ON latest.event_id = receipts.latest_event_id \
             WHERE headers.session_key = ? AND receipts.request_id = ?";

pub(crate) const PLACEMENTS_SQL: &str = "SELECT receipts.request_id, \
                    opened.format_version, opened.encoding, opened.event_kind, opened.body, \
                    placed.format_version, placed.encoding, placed.event_kind, placed.body \
             FROM session_command_receipts AS receipts \
             JOIN session_headers AS headers ON headers.session_log_id = receipts.session_log_id \
             JOIN session_events AS opened ON opened.event_id = receipts.receipt_event_id \
             JOIN session_events AS placed ON placed.event_id = receipts.latest_event_id \
             WHERE headers.session_key = ? AND receipts.receipt_state = ? \
               AND placed.history_id = headers.current_history_id \
             ORDER BY placed.event_number";

pub(crate) const RECOVERY_SQL: &str = "SELECT DISTINCT headers.session_key \
             FROM session_command_receipts AS receipts \
             JOIN session_headers AS headers ON headers.session_log_id = receipts.session_log_id \
             JOIN session_events AS placed ON placed.event_id = receipts.latest_event_id \
             WHERE receipts.receipt_state = ? AND receipts.turn_id IS NOT NULL \
               AND placed.history_id = headers.current_history_id \
             ORDER BY headers.session_key";
