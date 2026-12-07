//! The draft journal: text in progress kept in the log's file, never numbered (R46).
//!
//! One journal per open part and attempt. Each row has a contiguous ordinal, which is also the
//! text revision it makes, and names the revision it extends. A `Replace` row sets the text and
//! retires every older row in the same save; an `Append` row adds to it. A gap, a stale row, a
//! duplicate, a row on the wrong base, a row from an old attempt, and a row for an item that is
//! not open are refused inside the save and leave the journal unchanged.

use sqlx::{Row, SqliteConnection};
use switchboard_session_payloads::ItemId;

use crate::{
    SessionLogHistoryId, SessionLogIdMint, SessionLogKey, SessionLogStoreError,
    schema::{DraftEncoding, DraftLayout, DraftPart, ItemState, decode_kind},
};

/// One draft save for one open part.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DraftRowInput {
    pub session_key: SessionLogKey,
    /// The history the text was taken in. A row for a history the session no longer has is
    /// refused, even when its item and revision would fit the new one.
    pub history_id: SessionLogHistoryId,
    pub item_id: ItemId,
    pub part: DraftPart,
    pub attempt: u32,
    /// The revision this row makes: the previous revision plus one; 1 for the first row.
    pub revision: u64,
    /// The revision this row extends; 0 for the first row of a journal.
    pub extends_revision: u64,
    pub layout: DraftLayout,
    pub text: String,
    /// When the writer took this text, from the injected clock.
    pub captured_at_ms: i64,
}

/// Why one draft save was refused; the journal is unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum DraftRefusal {
    #[error("the session has no log")]
    UnknownSession,
    #[error("the draft was taken in a history the session no longer has")]
    ReplacedHistory,
    #[error("the item is not open in the session's current history")]
    ItemNotOpen,
    #[error("the draft is from an older attempt than the journal's")]
    OldAttempt,
    #[error("the draft's revision is older than the journal's")]
    Stale,
    #[error("the draft's revision was already saved")]
    Duplicate,
    #[error("the draft's revision leaves a gap in the journal")]
    Gap,
    #[error("the draft extends a revision the journal does not have")]
    WrongBase,
    #[error("the first row of a journal must be a Replace")]
    FirstRowNotReplace,
}

/// The journal's bounds. Past either, the save retires every older row by writing one
/// `Replace` row of the whole text instead, in the same save.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DraftBounds {
    pub max_rows: u32,
    pub max_bytes: u64,
}

impl Default for DraftBounds {
    fn default() -> Self {
        Self {
            max_rows: 64,
            max_bytes: 1024 * 1024,
        }
    }
}

/// A saved draft row's place in its journal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DraftSaved {
    pub revision: u64,
    /// The layout actually saved: an `Append` past the bounds is saved as a `Replace`.
    pub saved_layout: DraftLayout,
    pub retired_rows: u64,
}

/// The text so far of one open part, as its journal rebuilds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DraftText {
    pub part: DraftPart,
    pub attempt: u32,
    pub revision: u64,
    pub text: String,
    pub captured_at_ms: i64,
}

/// Rebuilds a journal's text from its rows in ordinal order: a `Replace` sets the text and
/// an `Append` adds to it.
#[must_use]
pub fn fold_draft_rows<'row>(rows: impl IntoIterator<Item = (DraftLayout, &'row str)>) -> String {
    let mut text = String::new();
    for (layout, row_text) in rows {
        match layout {
            DraftLayout::Replace => {
                text.clear();
                text.push_str(row_text);
            }
            DraftLayout::Append => text.push_str(row_text),
        }
    }
    text
}

pub(crate) async fn save_draft_row(
    connection: &mut SqliteConnection,
    ids: &SessionLogIdMint,
    at_ms: i64,
    bounds: DraftBounds,
    input: &DraftRowInput,
) -> Result<Result<DraftSaved, DraftRefusal>, SessionLogStoreError> {
    let Some(history_id) = current_history(connection, &input.session_key).await? else {
        return Ok(Err(DraftRefusal::UnknownSession));
    };
    if history_id != input.history_id.as_str() {
        return Ok(Err(DraftRefusal::ReplacedHistory));
    }
    let state: Option<String> = sqlx::query_scalar(
        "SELECT item_state FROM session_items WHERE history_id = ? AND item_id = ?",
    )
    .bind(&history_id)
    .bind(input.item_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    match state.as_deref().map(decode_kind::<ItemState>).transpose()? {
        Some(ItemState::Open) => {}
        Some(ItemState::Finished | ItemState::Interrupted) | None => {
            return Ok(Err(DraftRefusal::ItemNotOpen));
        }
    }
    let part = input.part.as_stored();
    let newest_attempt: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(attempt) FROM session_drafts WHERE history_id = ? AND item_id = ? AND part_key = ?",
    )
    .bind(&history_id)
    .bind(input.item_id.as_str())
    .bind(part)
    .fetch_one(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    let attempt = i64::from(input.attempt);
    let current_revision = match newest_attempt {
        Some(newest) if attempt < newest => return Ok(Err(DraftRefusal::OldAttempt)),
        Some(newest) if attempt == newest => {
            journal_revision(connection, &history_id, input, part).await?
        }
        // A newer attempt starts a journal of its own and retires the older attempts'.
        Some(_) | None => 0,
    };
    if let Err(refusal) = check_revision(input, current_revision) {
        return Ok(Err(refusal));
    }
    if newest_attempt.is_some_and(|newest| attempt > newest) {
        sqlx::query(
            "DELETE FROM session_drafts WHERE history_id = ? AND item_id = ? AND part_key = ? AND attempt < ?",
        )
        .bind(&history_id)
        .bind(input.item_id.as_str())
        .bind(part)
        .bind(attempt)
        .execute(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    }
    let (layout, text) = match input.layout {
        DraftLayout::Replace => (DraftLayout::Replace, input.text.clone()),
        DraftLayout::Append => {
            let (rows, bytes) = journal_size(connection, &history_id, input, part).await?;
            let new_bytes = u64::try_from(input.text.len()).unwrap_or(u64::MAX);
            if rows.saturating_add(1) > u64::from(bounds.max_rows)
                || bytes.saturating_add(new_bytes) > bounds.max_bytes
            {
                let mut whole = journal_text(connection, &history_id, input, part).await?;
                whole.push_str(&input.text);
                (DraftLayout::Replace, whole)
            } else {
                (DraftLayout::Append, input.text.clone())
            }
        }
    };
    let revision =
        i64::try_from(input.revision).map_err(|_| SessionLogStoreError::InvalidRow("revision"))?;
    sqlx::query(
        "INSERT INTO session_drafts \
         (draft_row_id, history_id, item_id, part_key, attempt, ordinal, extends_revision, layout, \
          encoding, byte_len, text, captured_at, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(ids.mint_text(at_ms))
    .bind(&history_id)
    .bind(input.item_id.as_str())
    .bind(part)
    .bind(attempt)
    .bind(revision)
    .bind(
        i64::try_from(input.extends_revision)
            .map_err(|_| SessionLogStoreError::InvalidRow("extends_revision"))?,
    )
    .bind(layout.as_stored())
    .bind(DraftEncoding::Utf8.as_stored())
    .bind(i64::try_from(text.len()).unwrap_or(i64::MAX))
    .bind(&text)
    .bind(input.captured_at_ms)
    .bind(at_ms)
    .bind(at_ms)
    .execute(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    let retired_rows = if layout == DraftLayout::Replace {
        sqlx::query(
            "DELETE FROM session_drafts \
             WHERE history_id = ? AND item_id = ? AND part_key = ? AND attempt = ? AND ordinal < ?",
        )
        .bind(&history_id)
        .bind(input.item_id.as_str())
        .bind(part)
        .bind(attempt)
        .bind(revision)
        .execute(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?
        .rows_affected()
    } else {
        0
    };
    Ok(Ok(DraftSaved {
        revision: input.revision,
        saved_layout: layout,
        retired_rows,
    }))
}

fn check_revision(input: &DraftRowInput, current_revision: u64) -> Result<(), DraftRefusal> {
    let next = current_revision.saturating_add(1);
    if input.revision < current_revision {
        return Err(DraftRefusal::Stale);
    }
    if input.revision == current_revision {
        return Err(DraftRefusal::Duplicate);
    }
    if input.revision > next {
        return Err(DraftRefusal::Gap);
    }
    if input.extends_revision != current_revision {
        return Err(DraftRefusal::WrongBase);
    }
    if current_revision == 0 && input.layout != DraftLayout::Replace {
        return Err(DraftRefusal::FirstRowNotReplace);
    }
    Ok(())
}

async fn journal_revision(
    connection: &mut SqliteConnection,
    history_id: &str,
    input: &DraftRowInput,
    part: &str,
) -> Result<u64, SessionLogStoreError> {
    let newest: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(ordinal) FROM session_drafts \
         WHERE history_id = ? AND item_id = ? AND part_key = ? AND attempt = ?",
    )
    .bind(history_id)
    .bind(input.item_id.as_str())
    .bind(part)
    .bind(i64::from(input.attempt))
    .fetch_one(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    u64::try_from(newest.unwrap_or(0)).map_err(|_| SessionLogStoreError::InvalidRow("ordinal"))
}

async fn journal_size(
    connection: &mut SqliteConnection,
    history_id: &str,
    input: &DraftRowInput,
    part: &str,
) -> Result<(u64, u64), SessionLogStoreError> {
    let row = sqlx::query(
        "SELECT COUNT(*), COALESCE(SUM(byte_len), 0) FROM session_drafts \
         WHERE history_id = ? AND item_id = ? AND part_key = ? AND attempt = ?",
    )
    .bind(history_id)
    .bind(input.item_id.as_str())
    .bind(part)
    .bind(i64::from(input.attempt))
    .fetch_one(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    let rows: i64 = row.get(0);
    let bytes: i64 = row.get(1);
    Ok((
        u64::try_from(rows).unwrap_or(0),
        u64::try_from(bytes).unwrap_or(0),
    ))
}

async fn journal_text(
    connection: &mut SqliteConnection,
    history_id: &str,
    input: &DraftRowInput,
    part: &str,
) -> Result<String, SessionLogStoreError> {
    let rows = sqlx::query(
        "SELECT layout, text FROM session_drafts \
         WHERE history_id = ? AND item_id = ? AND part_key = ? AND attempt = ? ORDER BY ordinal",
    )
    .bind(history_id)
    .bind(input.item_id.as_str())
    .bind(part)
    .bind(i64::from(input.attempt))
    .fetch_all(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    let decoded = rows
        .iter()
        .map(|row| {
            Ok((
                decode_kind::<DraftLayout>(row.get(0))?,
                row.get::<&str, _>(1),
            ))
        })
        .collect::<Result<Vec<_>, SessionLogStoreError>>()?;
    Ok(fold_draft_rows(decoded))
}

/// The text so far of every open part of one item, from each part's newest attempt.
pub(crate) async fn item_draft_texts(
    connection: &mut SqliteConnection,
    history_id: &str,
    item_id: &str,
) -> Result<Vec<DraftText>, SessionLogStoreError> {
    let rows = sqlx::query(
        "SELECT part_key, attempt, ordinal, layout, text, captured_at FROM session_drafts \
         WHERE history_id = ? AND item_id = ? \
           AND attempt = (SELECT MAX(attempt) FROM session_drafts AS newest \
                          WHERE newest.history_id = session_drafts.history_id \
                            AND newest.item_id = session_drafts.item_id \
                            AND newest.part_key = session_drafts.part_key) \
         ORDER BY part_key, ordinal",
    )
    .bind(history_id)
    .bind(item_id)
    .fetch_all(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    let mut texts: Vec<DraftText> = Vec::new();
    for row in rows {
        let part: DraftPart = decode_kind(row.get(0))?;
        let attempt = u32::try_from(row.get::<i64, _>(1))
            .map_err(|_| SessionLogStoreError::InvalidRow("attempt"))?;
        let revision = u64::try_from(row.get::<i64, _>(2))
            .map_err(|_| SessionLogStoreError::InvalidRow("ordinal"))?;
        let layout: DraftLayout = decode_kind(row.get(3))?;
        let text: &str = row.get(4);
        let captured_at_ms: i64 = row.get(5);
        match texts.last_mut() {
            Some(current) if current.part == part => {
                current.text = fold_draft_rows([
                    (DraftLayout::Replace, current.text.as_str()),
                    (layout, text),
                ]);
                current.revision = revision;
                current.captured_at_ms = captured_at_ms;
            }
            _ => texts.push(DraftText {
                part,
                attempt,
                revision,
                text: fold_draft_rows([(layout, text)]),
                captured_at_ms,
            }),
        }
    }
    Ok(texts)
}

pub(crate) async fn delete_item_drafts(
    connection: &mut SqliteConnection,
    history_id: &str,
    item_id: &str,
) -> Result<u64, SessionLogStoreError> {
    Ok(
        sqlx::query("DELETE FROM session_drafts WHERE history_id = ? AND item_id = ?")
            .bind(history_id)
            .bind(item_id)
            .execute(&mut *connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?
            .rows_affected(),
    )
}

pub(crate) async fn current_history(
    connection: &mut SqliteConnection,
    session_key: &SessionLogKey,
) -> Result<Option<String>, SessionLogStoreError> {
    sqlx::query_scalar("SELECT current_history_id FROM session_headers WHERE session_key = ?")
        .bind(session_key.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)
}

#[cfg(test)]
#[path = "draft_journal_test.rs"]
mod tests;
