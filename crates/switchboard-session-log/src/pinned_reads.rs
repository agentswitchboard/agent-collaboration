//! Reads as of one saved event N (R52, R53): each item's newest saved body at or before N,
//! at its fixed place. Text still being written lives only in the draft journal and is never
//! read here. The store's reads call these on its one connection.

use sqlx::{Row, SqliteConnection};
use switchboard_session_payloads::Item;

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

/// The items of `history_id` as of event `as_of`, inside `window`. An item first saved after
/// `as_of` is absent; an item corrected after `as_of` reads with its body at `as_of`.
pub(crate) async fn items_as_of(
    connection: &mut SqliteConnection,
    codec: &SessionLogCodec,
    history_id: &SessionLogHistoryId,
    as_of: u64,
    window: PlaceWindow,
) -> Result<Vec<ItemAsOf>, SessionLogStoreError> {
    let (sql, bound, limit) = item_window_sql(window);
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(history_id.as_str())
        .bind(bound)
        .bind(stored_number(as_of))
        .bind(i64::from(limit))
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
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT items.place, events.event_number, events.format_version, events.encoding, \
                events.event_kind, events.request_id, events.body \
         FROM session_items AS items \
         JOIN session_events AS events \
           ON events.history_id = items.history_id AND events.item_id = items.item_id \
         WHERE items.history_id = ? AND items.item_id = ? \
           AND events.event_number <= ? AND events.event_kind IN {ITEM_EVENT_KINDS} \
         ORDER BY events.event_number DESC LIMIT 1"
    )))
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

pub(crate) fn item_window_sql(window: PlaceWindow) -> (String, i64, u32) {
    let (place_filter, order, bound, limit) = match window {
        PlaceWindow::Older { before, limit } => (
            "items.place < ?",
            "DESC",
            before.map_or(i64::MAX, stored_number),
            limit,
        ),
        PlaceWindow::Newer { after, limit } => {
            ("items.place > ?", "ASC", stored_number(after), limit)
        }
    };
    let statement = format!(
        "SELECT items.place, events.event_number, events.format_version, events.encoding, \
                events.event_kind, events.request_id, events.body \
         FROM session_items AS items \
         JOIN session_events AS events \
           ON events.history_id = items.history_id AND events.item_id = items.item_id \
         WHERE items.history_id = ? AND {place_filter} \
           AND events.event_number = ( \
             SELECT MAX(latest.event_number) FROM session_events AS latest \
             WHERE latest.history_id = items.history_id AND latest.item_id = items.item_id \
               AND latest.event_number <= ? AND latest.event_kind IN {ITEM_EVENT_KINDS}) \
         ORDER BY items.place {order} LIMIT ?"
    );
    (statement, bound, limit)
}

#[cfg(test)]
#[path = "pinned_reads_test.rs"]
mod tests;
