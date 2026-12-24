//! The waiting list at a saved event (R72). A change saves only the ordered
//! pointers. A reader seeks once, then reads one queued event per waiting prompt.

use std::{
    collections::BTreeSet,
    num::{NonZeroU32, NonZeroU64},
};

use serde::{Deserialize, Serialize};
use sqlx::{Row, SqliteConnection};
use workspace_ids::RequestId;

use crate::{
    CommandEvent, CommandReceipt, ReceiptAction, SessionLogCodec, SessionLogEventId,
    SessionLogEventPayload, SessionLogHistoryId, SessionLogIdMint, SessionLogStoreError,
    WaitingEntry, WaitingState, session_rows::stored_flag,
};

/// A20 bounds both queue admission and the waiting list stored at each change.
pub const MAX_WAITING_ENTRIES: usize = 32;
const INVALID: SessionLogStoreError =
    SessionLogStoreError::InvalidRow("session_waiting_snapshots.entries_json");

const CURRENT_ENTRIES_SQL: &str = "SELECT waiting.request_id, waiting.queue_order, waiting.entry_version, \
    waiting.paused, waiting.queued_event_id, events.event_number \
    FROM session_waiting_prompts AS waiting \
    JOIN session_events AS events ON events.event_id = waiting.queued_event_id \
    WHERE waiting.session_log_id = ? AND events.history_id = ? ORDER BY waiting.queue_order";

const INSERT_SNAPSHOT_SQL: &str = "INSERT INTO session_waiting_snapshots \
    (snapshot_row_id, history_id, event_number, entries_json, created_at, updated_at) \
    VALUES (?, ?, ?, ?, ?, ?)";

pub(crate) const WAITING_SNAPSHOT_AS_OF_SQL: &str = "SELECT entries_json FROM session_waiting_snapshots \
    WHERE history_id = ? AND event_number <= ? ORDER BY event_number DESC LIMIT 1";

pub(crate) const WAITING_EVENT_BY_ID_SQL: &str = "SELECT format_version, encoding, event_kind, request_id, body, \
    history_id, event_number FROM session_events WHERE event_id = ?";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitingPointer {
    request_id: RequestId,
    order: NonZeroU32,
    version: NonZeroU32,
    state: WaitingState,
    queued_event_id: String,
    queued_event_number: NonZeroU64,
}

fn validate_pointers(entries: &[WaitingPointer], through: u64) -> Result<(), SessionLogStoreError> {
    if entries.len() > MAX_WAITING_ENTRIES {
        return Err(INVALID);
    }
    let mut requests = BTreeSet::new();
    let mut previous_order = 0;
    for entry in entries {
        SessionLogEventId::from_stored(entry.queued_event_id.clone())?;
        if entry.order.get() <= previous_order
            || !requests.insert(&entry.request_id)
            || entry.queued_event_number.get() > through
        {
            return Err(INVALID);
        }
        previous_order = entry.order.get();
    }
    Ok(())
}

/// Called on the command's transaction after its current waiting index has changed.
pub(crate) async fn save_snapshot(
    connection: &mut SqliteConnection,
    ids: &SessionLogIdMint,
    at_ms: i64,
    session_log_id: &str,
    history_id: &str,
    number: i64,
) -> Result<(), SessionLogStoreError> {
    let rows = sqlx::query(CURRENT_ENTRIES_SQL)
        .bind(session_log_id)
        .bind(history_id)
        .fetch_all(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let positive = |column: &str| {
            let value: i64 = row.try_get(column).map_err(|_| INVALID)?;
            u32::try_from(value)
                .ok()
                .and_then(NonZeroU32::new)
                .ok_or(INVALID)
        };
        let number: i64 = row.try_get("event_number").map_err(|_| INVALID)?;
        entries.push(WaitingPointer {
            request_id: row
                .try_get::<String, _>("request_id")
                .map_err(|_| INVALID)?
                .parse()
                .map_err(|_| INVALID)?,
            order: positive("queue_order")?,
            version: positive("entry_version")?,
            state: if stored_flag(row.try_get("paused").map_err(|_| INVALID)?, "paused")? {
                WaitingState::Paused
            } else {
                WaitingState::Queued
            },
            queued_event_id: row.try_get("queued_event_id").map_err(|_| INVALID)?,
            queued_event_number: u64::try_from(number)
                .ok()
                .and_then(NonZeroU64::new)
                .ok_or(INVALID)?,
        });
    }
    validate_pointers(&entries, u64::try_from(number).map_err(|_| INVALID)?)?;
    let json = serde_json::to_string(&entries).map_err(|_| INVALID)?;
    sqlx::query(INSERT_SNAPSHOT_SQL)
        .bind(ids.mint_text(at_ms))
        .bind(history_id)
        .bind(number)
        .bind(json)
        .bind(at_ms)
        .bind(at_ms)
        .execute(connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    Ok(())
}

pub(crate) async fn read_snapshot(
    connection: &mut SqliteConnection,
    codec: &SessionLogCodec,
    history: &SessionLogHistoryId,
    as_of: u64,
) -> Result<Vec<WaitingEntry>, SessionLogStoreError> {
    let row = sqlx::query(WAITING_SNAPSHOT_AS_OF_SQL)
        .bind(history.as_str())
        .bind(i64::try_from(as_of).unwrap_or(i64::MAX))
        .fetch_optional(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    let Some(row) = row else {
        return Ok(Vec::new());
    };
    let json: &str = row.try_get("entries_json").map_err(|_| INVALID)?;
    let entries: Vec<WaitingPointer> = serde_json::from_str(json).map_err(|_| INVALID)?;
    validate_pointers(&entries, as_of)?;
    let mut waiting = Vec::with_capacity(entries.len());
    for entry in entries {
        let row = sqlx::query(WAITING_EVENT_BY_ID_SQL)
            .bind(&entry.queued_event_id)
            .fetch_optional(&mut *connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?
            .ok_or(INVALID)?;
        let request_id: String = row.try_get("request_id").map_err(|_| INVALID)?;
        let number: i64 = row.try_get("event_number").map_err(|_| INVALID)?;
        if row.try_get::<&str, _>("history_id").map_err(|_| INVALID)? != history.as_str()
            || request_id != entry.request_id.as_str()
            || u64::try_from(number).ok() != Some(entry.queued_event_number.get())
        {
            return Err(INVALID);
        }
        let record = codec
            .decode(
                row.try_get("format_version").map_err(|_| INVALID)?,
                row.try_get("encoding").map_err(|_| INVALID)?,
                row.try_get("event_kind").map_err(|_| INVALID)?,
                request_id,
                row.try_get("body").map_err(|_| INVALID)?,
            )
            .map_err(SessionLogStoreError::Decode)?;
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
            return Err(INVALID);
        };
        if queue_order != entry.order.get() {
            return Err(INVALID);
        }
        waiting.push(WaitingEntry {
            request_id: entry.request_id,
            order: entry.order.get(),
            version: entry.version.get(),
            state: entry.state,
            prompt,
            authority,
            queued_event_number: entry.queued_event_number.get(),
        });
    }
    Ok(waiting)
}

#[cfg(test)]
#[path = "waiting_snapshots_test.rs"]
mod tests;
