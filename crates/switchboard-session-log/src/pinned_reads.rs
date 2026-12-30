//! Reads as of one saved event N (R52, R53): each item's newest saved body at or before N,
//! at its fixed place. Text still being written lives only in the draft journal and is never
//! read here. The store's reads call these on its one connection.

use sqlx::{Row, SqliteConnection};
use switchboard_session_payloads::{
    FirstSeenAtMs, Item, ItemBody, ItemId, ItemOrder, SessionBody, TurnId,
};

use crate::{
    SessionLogCodec, SessionLogFault, SessionLogHistoryId, SessionLogKey, SessionLogStoreError,
    session_rows::{stored_count, stored_event, stored_flag},
};

/// What a page shows in place of an item it cannot read. It is never stored, so a Router that
/// can read the item shows it again.
const UNREADABLE_ITEM_NOTICE: &str = "This part could not be read.";

/// The item event kinds that carry a whole item body.
const ITEM_EVENT_KINDS: &str = "('itemOpened', 'itemFinished', 'itemCorrected', 'itemInterrupted')";

const NEWEST_EVENT: &str =
    "(SELECT newest_event_number FROM session_histories WHERE history_id = ?1)";

/// Which places of a history a pinned read wants, in which direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaceWindow {
    /// Places strictly below `before` (every place when `None`), newest first.
    Older { before: Option<u64>, limit: u32 },
    /// Places strictly above `after`, oldest first.
    Newer { after: u64, limit: u32 },
}

/// One item as it read at event N: its place, the saved event that carried this body, and the
/// body itself. A notice in place of an item whose event is gone has number 0, which no saved
/// event has.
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
        "{} AND items.place > ?3 AND items.place <= ?4 ORDER BY items.place {order} LIMIT ?5",
        displayed_items()
    );
    Some(PageStatement {
        sql,
        after: stored_number(after),
        through: stored_number(through),
        limit,
    })
}

/// The items a page shows as of event `?2` of history `?1`, each with the saved event its body
/// comes from.
///
/// At the newest event an item's body is its latest event's, even when that event is gone or of
/// a kind this Router does not know; its row is then shown as a notice, never as an older body.
/// At an earlier event only what was saved by then decides, so such an item shows the newest
/// body of a known kind it had, or is left out.
fn displayed_items() -> String {
    format!(
        "SELECT items.place, events.event_number, events.format_version, events.encoding, \
                events.event_kind, events.request_id, events.body, \
                items.item_id, items.item_row_id, items.turn_id, items.created_at \
         FROM session_items AS items \
         LEFT JOIN session_events AS events \
           ON events.history_id = items.history_id AND events.item_id = items.item_id \
          AND events.event_id = CASE WHEN ?2 >= {NEWEST_EVENT} THEN items.latest_event_id \
            ELSE (SELECT latest.event_id FROM session_events AS latest \
              WHERE latest.history_id = items.history_id AND latest.item_id = items.item_id \
                AND latest.event_number <= ?2 AND latest.event_kind IN {ITEM_EVENT_KINDS} \
              ORDER BY latest.event_number DESC LIMIT 1) END \
         WHERE items.history_id = ?1 \
           AND (events.event_id IS NOT NULL OR ?2 >= {NEWEST_EVENT})"
    )
}

/// One item as a page shows it: the binds of [`displayed_items`], and the item's id as `?3`.
fn displayed_item_statement() -> String {
    format!("{} AND items.item_id = ?3", displayed_items())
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
    match stored_event(codec, &row, 0)?.payload {
        crate::SessionLogEventPayload::TurnStarted { turn_id } => Ok(Some(turn_id)),
        crate::SessionLogEventPayload::TurnEnded { .. }
        | crate::SessionLogEventPayload::TurnInterrupted { .. } => Ok(None),
        _ => Err(SessionLogStoreError::InvalidRow("turn boundary")),
    }
}

/// The turn the last boundary at the cut opened, by the row the turn's start left in the index.
/// It names the turn when the start event itself cannot be read; an end names none.
const INDEXED_TURN_AT_CUT: &str = "SELECT turns.turn_id
    FROM session_events AS boundary INDEXED BY session_events_by_turn_boundary
    LEFT JOIN session_turns AS turns
      ON turns.history_id = boundary.history_id AND turns.started_event_id = boundary.event_id
    WHERE boundary.history_id = ? AND boundary.event_number <= ?
      AND boundary.event_kind IN ('turnStarted', 'turnEnded', 'turnInterrupted')
    ORDER BY boundary.event_number DESC LIMIT 1";

/// The open turn as a page shows it. One unreadable boundary does not take the page away.
pub(crate) async fn displayed_open_turn_as_of(
    connection: &mut SqliteConnection,
    codec: &SessionLogCodec,
    history_id: &SessionLogHistoryId,
    as_of: u64,
) -> Result<Option<TurnId>, SessionLogStoreError> {
    match open_turn_as_of(connection, codec, history_id, as_of).await {
        Err(error) if error.fault() == SessionLogFault::Row => {}
        read => return read,
    }
    let row = sqlx::query(INDEXED_TURN_AT_CUT)
        .bind(history_id.as_str())
        .bind(stored_number(as_of))
        .fetch_optional(connection)
        .await?;
    Ok(row
        .and_then(|row| row.try_get::<Option<String>, _>(0).ok().flatten())
        .and_then(|turn_id| turn_id.parse().ok()))
}

/// Only versions saved by the requested event are visible, even with a later place bound. An
/// item that cannot be read is shown as a notice, so it does not take the rest of the page away.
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
        .bind(stored_number(cut.event_number))
        .bind(page.after)
        .bind(page.through)
        .bind(i64::from(page.limit))
        .fetch_all(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    rows.iter().map(|row| displayed_item(codec, row)).collect()
}

/// One item of `history_id` as a page shows it at event `as_of`, or `None` when it was not saved
/// by then.
pub(crate) async fn displayed_item_as_of(
    connection: &mut SqliteConnection,
    codec: &SessionLogCodec,
    history_id: &SessionLogHistoryId,
    item_id: &str,
    as_of: u64,
) -> Result<Option<ItemAsOf>, SessionLogStoreError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(displayed_item_statement()))
        .bind(history_id.as_str())
        .bind(stored_number(as_of))
        .bind(item_id)
        .fetch_optional(&mut *connection)
        .await?;
    row.map(|row| displayed_item(codec, &row)).transpose()
}

/// One item of `history_id` as it was saved by event `as_of`, or `None` when it was not saved by
/// then. Decisions read this: an item that cannot be read is an error, never a notice.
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
            newest_event_number: stored_count(row.try_get(0)?, "newest_event_number")?,
            replaced: stored_flag(row.try_get(1)?, "replaced")?,
        })
    })
    .transpose()
}

fn item_row(
    codec: &SessionLogCodec,
    row: &sqlx::sqlite::SqliteRow,
) -> Result<ItemAsOf, SessionLogStoreError> {
    let item = stored_event(codec, row, 2)?
        .payload
        .item()
        .cloned()
        .ok_or(SessionLogStoreError::InvalidRow("item event has no item"))?;
    Ok(ItemAsOf {
        place: stored_count(row.try_get(0)?, "place")?,
        event_number: stored_count(row.try_get(1)?, "event_number")?,
        item,
    })
}

/// The item a page shows for one row of [`displayed_items`]: the saved item, or the notice.
fn displayed_item(
    codec: &SessionLogCodec,
    row: &sqlx::sqlite::SqliteRow,
) -> Result<ItemAsOf, SessionLogStoreError> {
    match item_row(codec, row) {
        Err(error) if error.fault() == SessionLogFault::Row => unreadable_item(row),
        read => read,
    }
}

/// The notice at an unreadable item's own place, under its own id. Whatever else of the row can
/// be read is kept; only the place is needed.
fn unreadable_item(row: &sqlx::sqlite::SqliteRow) -> Result<ItemAsOf, SessionLogStoreError> {
    let place = stored_count(row.try_get("place")?, "place")?;
    let id = ["item_id", "item_row_id"]
        .into_iter()
        .find_map(|column| row.try_get::<&str, _>(column).ok()?.parse::<ItemId>().ok())
        .ok_or(SessionLogStoreError::InvalidRow("item_id"))?;
    let created_at = row
        .try_get::<i64, _>("created_at")
        .ok()
        .and_then(|created| u64::try_from(created).ok())
        .unwrap_or(0);
    let first_seen_at_ms = FirstSeenAtMs::try_from(created_at.min(FirstSeenAtMs::MAX))
        .map_err(|_| SessionLogStoreError::InvalidRow("created_at"))?;
    Ok(ItemAsOf {
        place,
        event_number: row
            .try_get::<i64, _>("event_number")
            .ok()
            .and_then(|number| u64::try_from(number).ok())
            .unwrap_or(0),
        item: Item {
            id,
            turn: row
                .try_get::<&str, _>("turn_id")
                .ok()
                .and_then(|turn| turn.parse().ok()),
            order: ItemOrder::from(place),
            first_seen_at_ms,
            body: ItemBody::Session {
                body: SessionBody::Notice {
                    text: UNREADABLE_ITEM_NOTICE.to_owned(),
                },
            },
        },
    })
}

/// A count as SQLite stores it; a number past `i64::MAX` reads as the largest one.
fn stored_number(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[cfg(test)]
#[path = "pinned_reads_test.rs"]
mod tests;
