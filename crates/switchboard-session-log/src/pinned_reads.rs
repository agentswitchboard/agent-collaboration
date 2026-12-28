//! Reads as of one saved event N (R52, R53): each item's newest saved body at or before N,
//! at its fixed place. Text still being written lives only in the draft journal and is never
//! read here. The store's reads call these on its one connection.

use sqlx::{Row, SqliteConnection};
use switchboard_session_payloads::{Item, TurnId};

use crate::{
    SessionLogCodec, SessionLogHistoryId, SessionLogKey, SessionLogStoreError,
    session_rows::{stored_count, stored_flag},
};

/// The item event kinds that carry a whole item body.
const ITEM_EVENT_KINDS: &str = "('itemOpened', 'itemFinished', 'itemCorrected', 'itemInterrupted')";

/// Which places of a history a pinned read wants, in which direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaceWindow {
    /// Places strictly below `before` (every place when `None`), newest first.
    Older { before: Option<u64>, limit: u32 },
    /// Places strictly above `after`, oldest first.
    Newer { after: u64, limit: u32 },
}

/// One item as it read at event N: its place, the saved event that carried this body, and the
/// body itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ItemAsOf {
    pub place: u64,
    pub event_number: u64,
    pub item: Item,
}

/// What the log knows about one history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistoryStanding {
    pub newest_event_number: u64,
    pub replaced: bool,
}

/// Limit the walk by place, but select item versions by event number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ItemCut {
    pub event_number: u64,
    /// Highest saved place at capture, also an upper bound for older follow baselines.
    pub last_item_place: u64,
}

/// A history's head and current waiting list, read together between saves.
pub struct CapturedPosition {
    pub history_id: SessionLogHistoryId,
    pub cut: ItemCut,
    pub waiting: Vec<crate::WaitingEntry>,
    /// Waiting rows left out of `waiting` because they are damaged.
    pub unreadable_request_ids: Vec<String>,
}

struct PageStatement {
    sql: String,
    after: i64,
    through: i64,
    limit: u32,
}

fn page_statement(window: PlaceWindow, max_place: u64) -> Option<PageStatement> {
    let (order, after, through, limit) = match window {
        PlaceWindow::Older { before, limit } => (
            "DESC",
            0,
            before.map_or(max_place, |place| place.saturating_sub(1).min(max_place)),
            limit,
        ),
        PlaceWindow::Newer { after, limit } => ("ASC", after, max_place, limit),
    };
    if after >= through {
        return None;
    }
    let sql = format!(
        "SELECT items.place, events.event_number, events.format_version, events.encoding, \
                events.event_kind, events.request_id, events.body \
         FROM session_items AS items \
         JOIN session_events AS events \
           ON events.history_id = items.history_id AND events.item_id = items.item_id \
         WHERE items.history_id = ? AND items.place > ? AND items.place <= ? \
           AND events.event_number = ( \
             SELECT MAX(latest.event_number) FROM session_events AS latest \
             WHERE latest.history_id = items.history_id AND latest.item_id = items.item_id \
               AND latest.event_number <= ? AND latest.event_kind IN {ITEM_EVENT_KINDS}) \
         ORDER BY items.place {order} LIMIT ?"
    );
    Some(PageStatement {
        sql,
        after: stored_number(after),
        through: stored_number(through),
        limit,
    })
}

fn item_statement() -> String {
    format!(
        "SELECT items.place, events.event_number, events.format_version, events.encoding, \
                events.event_kind, events.request_id, events.body \
         FROM session_items AS items \
         JOIN session_events AS events \
           ON events.history_id = items.history_id AND events.item_id = items.item_id \
         WHERE items.history_id = ? AND items.item_id = ? \
           AND events.event_number <= ? AND events.event_kind IN {ITEM_EVENT_KINDS} \
         ORDER BY events.event_number DESC LIMIT 1"
    )
}

// The last boundary at the cut describes the session's turn, even when no
// item was opened or a later event has already closed the turn.
const TURN_AT_CUT: &str = "SELECT format_version, encoding, event_kind, request_id, body
    FROM session_events INDEXED BY session_events_by_turn_boundary
    WHERE history_id = ? AND event_number <= ?
      AND event_kind IN ('turnStarted', 'turnEnded', 'turnInterrupted')
    ORDER BY event_number DESC LIMIT 1";

pub(crate) async fn open_turn_as_of(
    connection: &mut SqliteConnection,
    codec: &SessionLogCodec,
    history_id: &SessionLogHistoryId,
    as_of: u64,
) -> Result<Option<TurnId>, SessionLogStoreError> {
    let row = sqlx::query(TURN_AT_CUT)
        .bind(history_id.as_str())
        .bind(stored_number(as_of))
        .fetch_optional(connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    let Some(row) = row else { return Ok(None) };
    let record = codec
        .decode(row.get(0), row.get(1), row.get(2), row.get(3), row.get(4))
        .map_err(SessionLogStoreError::Decode)?;
    match record.payload {
        crate::SessionLogEventPayload::TurnStarted { turn_id } => Ok(Some(turn_id)),
        crate::SessionLogEventPayload::TurnEnded { .. }
        | crate::SessionLogEventPayload::TurnInterrupted { .. } => Ok(None),
        _ => Err(SessionLogStoreError::InvalidRow("turn boundary")),
    }
}

/// Only versions saved by the requested event are visible, even with a later place bound.
pub(crate) async fn items_as_of(
    connection: &mut SqliteConnection,
    codec: &SessionLogCodec,
    history_id: &SessionLogHistoryId,
    cut: ItemCut,
    window: PlaceWindow,
) -> Result<Vec<ItemAsOf>, SessionLogStoreError> {
    let Some(page) = page_statement(window, cut.last_item_place) else {
        return Ok(Vec::new());
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(page.sql))
        .bind(history_id.as_str())
        .bind(page.after)
        .bind(page.through)
        .bind(stored_number(cut.event_number))
        .bind(i64::from(page.limit))
        .fetch_all(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    rows.into_iter().map(|row| item_row(codec, &row)).collect()
}

/// One item of `history_id` as of event `as_of`, or `None` when it was not saved by then.
pub(crate) async fn item_as_of(
    connection: &mut SqliteConnection,
    codec: &SessionLogCodec,
    history_id: &SessionLogHistoryId,
    item_id: &str,
    as_of: u64,
) -> Result<Option<ItemAsOf>, SessionLogStoreError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(item_statement()))
        .bind(history_id.as_str())
        .bind(item_id)
        .bind(stored_number(as_of))
        .fetch_optional(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    row.map(|row| item_row(codec, &row)).transpose()
}

/// Whether `history_id` is one of `session_key`'s histories, its newest saved number, and
/// whether it was replaced. Another session's history reads as unknown.
pub(crate) async fn history_standing(
    connection: &mut SqliteConnection,
    session_key: &SessionLogKey,
    history_id: &SessionLogHistoryId,
) -> Result<Option<HistoryStanding>, SessionLogStoreError> {
    let row = sqlx::query(
        "SELECT histories.newest_event_number, histories.replaced \
         FROM session_histories AS histories \
         JOIN session_headers AS headers ON headers.session_log_id = histories.session_log_id \
         WHERE histories.history_id = ? AND headers.session_key = ?",
    )
    .bind(history_id.as_str())
    .bind(session_key.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    row.map(|row| {
        Ok(HistoryStanding {
            newest_event_number: stored_count(row.get(0), "newest_event_number")?,
            replaced: stored_flag(row.get(1), "replaced")?,
        })
    })
    .transpose()
}

fn item_row(
    codec: &SessionLogCodec,
    row: &sqlx::sqlite::SqliteRow,
) -> Result<ItemAsOf, SessionLogStoreError> {
    let record = codec
        .decode(row.get(2), row.get(3), row.get(4), row.get(5), row.get(6))
        .map_err(SessionLogStoreError::Decode)?;
    let item = record
        .payload
        .item()
        .cloned()
        .ok_or(SessionLogStoreError::InvalidRow("item event has no item"))?;
    Ok(ItemAsOf {
        place: stored_count(row.get(0), "place")?,
        event_number: stored_count(row.get(1), "event_number")?,
        item,
    })
}

/// A count as SQLite stores it; a number past `i64::MAX` reads as the largest one.
fn stored_number(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[cfg(test)]
#[path = "pinned_reads_test.rs"]
mod tests;
