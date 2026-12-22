//! The log's body store (R78, R79): the full body of a large user message, flushed in its own
//! forced save before the receipt that names it, kept as long as the message, and released
//! after the event that records its prompt ended before it was placed.

use sqlx::{Row, SqliteConnection};
use switchboard_session_payloads::{BodyBlobId, Item, ItemBody, Sha512Hex, UserBody};

use crate::{SessionLogKey, SessionLogStoreError, session_rows::stored_flag};

/// One body to keep, before the receipt that names it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BodyBlobInput {
    pub blob_id: BodyBlobId,
    pub session_key: SessionLogKey,
    pub request_id: String,
    pub sha512_hex: Sha512Hex,
    pub media_type: String,
    pub name: String,
    pub is_text: bool,
    pub body: Vec<u8>,
}

/// What reading a body found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BodyBlobRead {
    /// The bytes asked for, and the body's whole length.
    Bytes { total_bytes: u64, bytes: Vec<u8> },
    /// The body was released; the receipt that named it stays.
    Released,
    /// No body with this id in this session.
    NotFound,
}

/// What a startup sweep did to the body store.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BodySweepReport {
    /// Bodies no receipt names: a stage killed between the body's flush and its receipt.
    pub removed_unnamed: u64,
    /// Bodies named only by a prompt that ended before it was placed.
    pub released_ended: u64,
}

/// Saves one body in the open transaction. Refused when the session has no log.
pub(crate) async fn insert_body(
    connection: &mut SqliteConnection,
    input: &BodyBlobInput,
    at_ms: i64,
) -> Result<bool, SessionLogStoreError> {
    let session_log_id: Option<String> =
        sqlx::query_scalar("SELECT session_log_id FROM session_headers WHERE session_key = ?")
            .bind(input.session_key.as_str())
            .fetch_optional(&mut *connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
    let Some(session_log_id) = session_log_id else {
        return Ok(false);
    };
    sqlx::query(
        "INSERT INTO session_body_blobs (blob_id, session_log_id, request_id, sha512_hex, media_type, name, \
         full_bytes, is_text, body, released, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?)",
    )
    .bind(input.blob_id.as_str())
    .bind(&session_log_id)
    .bind(&input.request_id)
    .bind(input.sha512_hex.as_str())
    .bind(&input.media_type)
    .bind(&input.name)
    .bind(i64::try_from(input.body.len()).map_err(|_| SessionLogStoreError::InvalidRow("full_bytes"))?)
    .bind(i64::from(input.is_text))
    .bind(input.body.as_slice())
    .bind(at_ms)
    .bind(at_ms)
    .execute(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    Ok(true)
}

/// Releases one body's bytes, keeping its row so the reference reads "released".
pub(crate) async fn release_body(
    connection: &mut SqliteConnection,
    blob_id: &BodyBlobId,
    at_ms: i64,
) -> Result<(), SessionLogStoreError> {
    sqlx::query(
        "UPDATE session_body_blobs SET body = NULL, released = 1, updated_at = ? WHERE blob_id = ?",
    )
    .bind(at_ms)
    .bind(blob_id.as_str())
    .execute(&mut *connection)
    .await
    .map(|_| ())
    .map_err(SessionLogStoreError::from_sqlx)
}

fn check_body_digest(row: &sqlx::sqlite::SqliteRow) -> Result<(), SessionLogStoreError> {
    let digest: &str = row
        .try_get("sha512_hex")
        .map_err(|_| SessionLogStoreError::InvalidRow("sha512_hex"))?;
    digest
        .parse::<Sha512Hex>()
        .map(|_| ())
        .map_err(|_| SessionLogStoreError::InvalidRow("sha512_hex"))
}

/// Reads `[offset, offset + max_bytes)` of a session's body, or all of it when `max_bytes` is
/// `None`. Another session's body reads as not found.
pub(crate) async fn read_body(
    connection: &mut SqliteConnection,
    session_key: &SessionLogKey,
    blob_id: &BodyBlobId,
    offset: u64,
    max_bytes: Option<u64>,
) -> Result<BodyBlobRead, SessionLogStoreError> {
    let row = sqlx::query(
        "SELECT blobs.released, blobs.full_bytes, blobs.body, blobs.sha512_hex FROM session_body_blobs AS blobs \
         JOIN session_headers AS headers ON headers.session_log_id = blobs.session_log_id \
         WHERE blobs.blob_id = ? AND headers.session_key = ?",
    )
    .bind(blob_id.as_str())
    .bind(session_key.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    let Some(row) = row else {
        return Ok(BodyBlobRead::NotFound);
    };
    check_body_digest(&row)?;
    if stored_flag(row.get(0), "released")? {
        return Ok(BodyBlobRead::Released);
    }
    let body: Option<Vec<u8>> = row.get(2);
    let body = body.ok_or(SessionLogStoreError::InvalidRow(
        "unreleased body without bytes",
    ))?;
    let total_bytes = u64::try_from(body.len()).unwrap_or(u64::MAX);
    let start = usize::try_from(offset.min(total_bytes)).unwrap_or(usize::MAX);
    let end = match max_bytes {
        Some(max) => {
            usize::try_from(offset.saturating_add(max).min(total_bytes)).unwrap_or(usize::MAX)
        }
        None => body.len(),
    };
    Ok(BodyBlobRead::Bytes {
        total_bytes,
        bytes: body.get(start..end).map(<[u8]>::to_vec).unwrap_or_default(),
    })
}

/// The whole text of a user message kept by reference, when it is text the person typed or
/// pasted (R78); an attachment is found by its name only.
pub(crate) async fn full_text_words(
    connection: &mut SqliteConnection,
    item: &Item,
) -> Result<Option<String>, SessionLogStoreError> {
    let ItemBody::User {
        body: UserBody::Message {
            body_ref: Some(body_ref),
            ..
        },
    } = &item.body
    else {
        return Ok(None);
    };
    let row =
        sqlx::query("SELECT is_text, body, sha512_hex FROM session_body_blobs WHERE blob_id = ?")
            .bind(body_ref.blob_id.as_str())
            .fetch_optional(&mut *connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
    let Some(row) = row else {
        return Ok(None);
    };
    check_body_digest(&row)?;
    if !stored_flag(row.get(0), "is_text")? {
        return Ok(Some(body_ref.name.clone()));
    }
    let body: Option<Vec<u8>> = row.get(1);
    Ok(body.map(|body| String::from_utf8_lossy(&body).into_owned()))
}

/// The startup sweep (R78): a body no receipt names is removed, since its stage is gone; a body
/// named only by a prompt that ended before it was placed is released. A pulled-back prompt's
/// body stays: the composer got its reference back, and a repeat of the pull-back names it
/// again (R60, R67).
pub(crate) async fn sweep_bodies(
    connection: &mut SqliteConnection,
    at_ms: i64,
) -> Result<BodySweepReport, SessionLogStoreError> {
    let removed = sqlx::query(
        "DELETE FROM session_body_blobs WHERE NOT EXISTS (SELECT 1 FROM session_command_receipts AS receipts \
         WHERE receipts.session_log_id = session_body_blobs.session_log_id \
           AND receipts.request_id = session_body_blobs.request_id)",
    )
    .execute(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?
    .rows_affected();
    let released = sqlx::query(
        "UPDATE session_body_blobs SET body = NULL, released = 1, updated_at = ? \
         WHERE released = 0 AND EXISTS (SELECT 1 FROM session_command_receipts AS receipts \
           WHERE receipts.session_log_id = session_body_blobs.session_log_id \
             AND receipts.request_id = session_body_blobs.request_id \
             AND receipts.receipt_state IN ('cancelled', 'expired', 'refused', \
               'failedBeforeEffect', 'retired'))",
    )
    .bind(at_ms)
    .execute(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?
    .rows_affected();
    Ok(BodySweepReport {
        removed_unnamed: removed,
        released_ended: released,
    })
}
