//! Reads as of one saved event N (R52, R53): each item's newest saved body at or before N,
//! at its fixed place. Text still being written lives only in the draft journal and is never
//! read here. The store's reads call these on its one connection.

use sqlx::{Row, SqliteConnection};
use switchboard_session_payloads::{FirstSeenAtMs, Item, ItemBody, ItemOrder, SessionBody};

use crate::{
    SessionLogCodec, SessionLogHistoryId, SessionLogKey, SessionLogStoreError,
    session_rows::{stored_count, stored_flag},
};

// The projection proves the item exists at the head even when its event is gone.
// Older snapshots require evidence at or before their own cut, never a later body.
const PINNED_ITEMS: &str = "SELECT items.place, items.item_id, items.turn_id, items.created_at,
        events.event_number, events.format_version, events.encoding, events.event_kind,
        events.request_id, events.body
    FROM session_items AS items
    JOIN session_histories AS history ON history.history_id = items.history_id
    LEFT JOIN session_events AS events
      ON events.history_id = items.history_id AND events.item_id = items.item_id
     AND events.event_id = CASE WHEN ?1 >= history.newest_event_number THEN items.latest_event_id
        ELSE (SELECT prior.event_id FROM session_events AS prior
              WHERE prior.history_id = items.history_id AND prior.item_id = items.item_id
                AND prior.event_number <= ?1
                AND prior.event_kind IN ('itemOpened','itemFinished','itemCorrected','itemInterrupted')
              ORDER BY prior.event_number DESC LIMIT 1) END
    WHERE items.history_id = ?2 AND (events.event_id IS NOT NULL OR ?1 >= history.newest_event_number)";

/// Which places of a history a pinned read wants, in which direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaceWindow {
    /// Places strictly below `before` (every place when `None`), newest first.
    Older { before: Option<u64>, limit: u32 },
    /// Places strictly above `after`, oldest first.
    Newer { after: u64, limit: u32 },
}

/// One item as it read at event N: its place, the saved event that carried this body, and the
/// body itself. A missing or unreadable revision is shown as a notice with number zero.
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
    let (place_filter, order, bound, limit) = match window {
        PlaceWindow::Older { before, limit } => (
            "items.place < ?3",
            "DESC",
            before.map_or(i64::MAX, stored_number),
            limit,
        ),
        PlaceWindow::Newer { after, limit } => {
            ("items.place > ?3", "ASC", stored_number(after), limit)
        }
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{PINNED_ITEMS} AND {place_filter} ORDER BY items.place {order} LIMIT ?4"
    )))
    .bind(stored_number(as_of))
    .bind(history_id.as_str())
    .bind(bound)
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
        "{PINNED_ITEMS} AND items.item_id = ?3"
    )))
    .bind(stored_number(as_of))
    .bind(history_id.as_str())
    .bind(item_id)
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
            newest_event_number: stored_count(
                row.try_get("newest_event_number")?,
                "newest_event_number",
            )?,
            replaced: stored_flag(row.try_get("replaced")?, "replaced")?,
        })
    })
    .transpose()
}

fn item_row(
    codec: &SessionLogCodec,
    row: &sqlx::sqlite::SqliteRow,
) -> Result<ItemAsOf, SessionLogStoreError> {
    let (item, event_number, _) = display_item(codec, row)?;
    Ok(ItemAsOf {
        place: item.order.get(),
        event_number,
        item,
    })
}

/// Only display reads may substitute an item. A missing revision gets zero so
/// it cannot confirm a search hit against a real (one-based) event number.
pub(crate) fn display_item(
    codec: &SessionLogCodec,
    row: &sqlx::sqlite::SqliteRow,
) -> Result<(Item, u64, bool), SessionLogStoreError> {
    let number = match row.try_get::<Option<i64>, _>("event_number") {
        Ok(Some(number)) if number > 0 => Some(stored_count(number, "event_number")?),
        Ok(_) | Err(sqlx::Error::ColumnDecode { .. }) => None,
        Err(error) => return Err(error.into()),
    };
    if let Some(number) = number {
        match decoded_item(codec, row) {
            Ok(item) => return Ok((item, number, false)),
            Err(error) if error.fault() == crate::SessionLogFault::RowFault => {}
            Err(error) => return Err(error),
        }
    }
    let item = Item {
        id: row
            .try_get::<&str, _>("item_id")?
            .parse()
            .map_err(|_| SessionLogStoreError::InvalidRow("item_id"))?,
        turn: row
            .try_get::<Option<&str>, _>("turn_id")?
            .map(str::parse)
            .transpose()
            .map_err(|_| SessionLogStoreError::InvalidRow("turn_id"))?,
        order: ItemOrder::from(stored_count(row.try_get("place")?, "place")?),
        first_seen_at_ms: FirstSeenAtMs::try_from(stored_count(
            row.try_get("created_at")?,
            "created_at",
        )?)
        .map_err(|_| SessionLogStoreError::InvalidRow("created_at"))?,
        body: ItemBody::Session {
            body: SessionBody::Notice {
                text: "This part could not be read.".to_owned(),
            },
        },
    };
    Ok((item, number.unwrap_or_default(), true))
}

pub(crate) fn decoded_item(
    codec: &SessionLogCodec,
    row: &sqlx::sqlite::SqliteRow,
) -> Result<Item, SessionLogStoreError> {
    let record = codec
        .decode(
            row.try_get("format_version")?,
            row.try_get("encoding")?,
            row.try_get("event_kind")?,
            row.try_get("request_id")?,
            row.try_get("body")?,
        )
        .map_err(SessionLogStoreError::Decode)?;
    let item = record
        .payload
        .item()
        .ok_or(SessionLogStoreError::InvalidRow("item event has no item"))?;
    if item.id.as_str() != row.try_get::<&str, _>("item_id")? {
        return Err(SessionLogStoreError::InvalidRow("item_id"));
    }
    Ok(item.clone())
}

/// A count as SQLite stores it; a number past `i64::MAX` reads as the largest one.
fn stored_number(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[cfg(test)]
#[path = "pinned_reads_test.rs"]
mod tests;
