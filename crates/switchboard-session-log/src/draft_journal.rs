//! The draft journal: text in progress kept in the log's file, never numbered (R46).
//!
//! One journal per open part and attempt. Each row has a contiguous ordinal, which is also the
//! text revision it makes, and names the revision it extends. A `Replace` row sets the text and
//! retires every older row in the same save; an `Append` row adds to it. A gap, a stale row, a
//! duplicate, a row on the wrong base, a row from an old attempt, and a row for an item that is
//! not open are refused inside the save and leave the journal unchanged.

use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};
use switchboard_session_payloads::ItemId;

use crate::{
    SessionLogHistoryId, SessionLogIdMint, SessionLogKey, SessionLogStoreError,
    draft_cut::{
        DraftCut, KeptDraftText, encoded_len, exceeds_limit, extend_cut, keep_within_limit,
        may_exceed_limit,
    },
    schema::{DraftEncoding, DraftLayout, DraftPart, ItemState, decode_kind},
    session_rows::{stored_count, stored_flag},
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
    /// The text kept; when cut, the part's kept start and end (R32).
    pub text: String,
    /// `Some` exactly when the text was cut to the item size limit: the full UTF-8 size of
    /// the text it stands for (R46).
    pub full_bytes: Option<u64>,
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
    // Every row is held within the part's item size limit (D22, R32, R46): a Replace past it is
    // cut. An Append onto a cut journal keeps the cut's true start as it is and rolls only its
    // end; an Append that would pass the limit or the journal's bounds becomes one Replace of
    // the whole text so far, cut if it must be. Either retires the older rows.
    let (layout, kept) = match input.layout {
        DraftLayout::Replace => (
            DraftLayout::Replace,
            keep_within_limit(input.part, input.text.clone()),
        ),
        DraftLayout::Append => {
            let size = journal_size(connection, &history_id, input, part).await?;
            let new_bytes = byte_len(&input.text);
            let over_bounds = size.rows.saturating_add(1) > u64::from(bounds.max_rows)
                || size.bytes.saturating_add(new_bytes) > bounds.max_bytes;
            let current = if size.cut
                || over_bounds
                || may_exceed_limit(input.part, size.bytes.saturating_add(new_bytes))
            {
                Some(journal_text(connection, &history_id, input, part).await?)
            } else {
                None
            };
            match current {
                Some(KeptDraftText {
                    text,
                    cut: Some(cut),
                }) => (
                    DraftLayout::Replace,
                    extend_cut(input.part, &text, cut, &input.text),
                ),
                Some(current)
                    if over_bounds
                        || exceeds_limit(
                            input.part,
                            encoded_len(&current.text).saturating_add(encoded_len(&input.text)),
                        ) =>
                {
                    let mut whole = current.text;
                    whole.push_str(&input.text);
                    (DraftLayout::Replace, keep_within_limit(input.part, whole))
                }
                Some(_) | None => (
                    DraftLayout::Append,
                    KeptDraftText {
                        text: input.text.clone(),
                        cut: None,
                    },
                ),
            }
        }
    };
    let text = kept.text;
    let (full_byte_len, head_byte_len) = match kept.cut {
        Some(cut) => (
            Some(
                i64::try_from(cut.full_bytes)
                    .map_err(|_| SessionLogStoreError::InvalidRow("full_byte_len"))?,
            ),
            Some(
                i64::try_from(cut.head_bytes)
                    .map_err(|_| SessionLogStoreError::InvalidRow("cut_head_byte_len"))?,
            ),
        ),
        None => (None, None),
    };
    let revision =
        i64::try_from(input.revision).map_err(|_| SessionLogStoreError::InvalidRow("revision"))?;
    sqlx::query(
        "INSERT INTO session_drafts \
         (draft_row_id, history_id, item_id, part_key, attempt, ordinal, extends_revision, layout, \
          encoding, byte_len, text, cut, full_byte_len, cut_head_byte_len, captured_at, \
          created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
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
    .bind(i64::from(full_byte_len.is_some()))
    .bind(full_byte_len)
    .bind(head_byte_len)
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

/// How much one journal holds: its rows, their bytes, and whether its text is cut.
struct JournalSize {
    rows: u64,
    bytes: u64,
    cut: bool,
}

async fn journal_size(
    connection: &mut SqliteConnection,
    history_id: &str,
    input: &DraftRowInput,
    part: &str,
) -> Result<JournalSize, SessionLogStoreError> {
    let row = sqlx::query(
        "SELECT COUNT(*), COALESCE(SUM(byte_len), 0), COALESCE(MAX(cut), 0) FROM session_drafts \
         WHERE history_id = ? AND item_id = ? AND part_key = ? AND attempt = ?",
    )
    .bind(history_id)
    .bind(input.item_id.as_str())
    .bind(part)
    .bind(i64::from(input.attempt))
    .fetch_one(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    Ok(JournalSize {
        rows: stored_count(row.try_get(0)?, "session_drafts.count")?,
        bytes: stored_count(row.try_get(1)?, "session_drafts.byte_len")?,
        cut: stored_flag(row.try_get(2)?, "session_drafts.cut")?,
    })
}

async fn journal_text(
    connection: &mut SqliteConnection,
    history_id: &str,
    input: &DraftRowInput,
    part: &str,
) -> Result<KeptDraftText, SessionLogStoreError> {
    let rows = sqlx::query(
        "SELECT layout, text, cut, full_byte_len, cut_head_byte_len FROM session_drafts \
         WHERE history_id = ? AND item_id = ? AND part_key = ? AND attempt = ? ORDER BY ordinal",
    )
    .bind(history_id)
    .bind(input.item_id.as_str())
    .bind(part)
    .bind(i64::from(input.attempt))
    .fetch_all(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    let mut kept = KeptDraftText {
        text: String::new(),
        cut: None,
    };
    for row in &rows {
        apply_stored_row(&mut kept, &StoredDraftRow::read(row)?)?;
    }
    Ok(kept)
}

/// One stored draft row's layout, text and cut, checked against each other.
struct StoredDraftRow<'row> {
    layout: DraftLayout,
    text: &'row str,
    cut: Option<DraftCut>,
}

impl<'row> StoredDraftRow<'row> {
    fn read(row: &'row SqliteRow) -> Result<Self, SessionLogStoreError> {
        let layout: DraftLayout = decode_kind(row.try_get("layout")?)?;
        let text: &str = row.try_get("text")?;
        let is_cut = stored_flag(row.try_get("cut")?, "session_drafts.cut")?;
        let full: Option<i64> = row.try_get("full_byte_len")?;
        let head: Option<i64> = row.try_get("cut_head_byte_len")?;
        let cut = match (is_cut, full, head) {
            (false, None, None) => None,
            (true, Some(full), Some(head)) => {
                let full = stored_count(full, "session_drafts.full_byte_len")?;
                if full < byte_len(text) {
                    return Err(SessionLogStoreError::InvalidRow(
                        "session_drafts.full_byte_len",
                    ));
                }
                let head = stored_count(head, "session_drafts.cut_head_byte_len")?;
                let ends_on_a_character = usize::try_from(head)
                    .is_ok_and(|head| head <= text.len() && text.is_char_boundary(head));
                if !ends_on_a_character {
                    return Err(SessionLogStoreError::InvalidRow(
                        "session_drafts.cut_head_byte_len",
                    ));
                }
                Some(DraftCut {
                    full_bytes: full,
                    head_bytes: head,
                })
            }
            (false, Some(_), _) | (true, None, _) => {
                return Err(SessionLogStoreError::InvalidRow(
                    "session_drafts.full_byte_len",
                ));
            }
            (false, None, Some(_)) | (true, Some(_), None) => {
                return Err(SessionLogStoreError::InvalidRow(
                    "session_drafts.cut_head_byte_len",
                ));
            }
        };
        // Appends follow only a journal that is not cut, and are never cut themselves.
        if layout == DraftLayout::Append && cut.is_some() {
            return Err(SessionLogStoreError::InvalidRow("session_drafts.cut"));
        }
        Ok(Self { layout, text, cut })
    }
}

/// Folds one stored row onto the text so far: a `Replace` sets the text and its cut; an
/// `Append` adds to a text that is not cut.
fn apply_stored_row(
    kept: &mut KeptDraftText,
    row: &StoredDraftRow<'_>,
) -> Result<(), SessionLogStoreError> {
    match row.layout {
        DraftLayout::Replace => {
            kept.text = fold_draft_rows([(DraftLayout::Replace, row.text)]);
            kept.cut = row.cut;
        }
        DraftLayout::Append => {
            if kept.cut.is_some() {
                return Err(SessionLogStoreError::InvalidRow("session_drafts.layout"));
            }
            kept.text.push_str(row.text);
        }
    }
    Ok(())
}

fn byte_len(text: &str) -> u64 {
    u64::try_from(text.len()).unwrap_or(u64::MAX)
}

/// The text so far of every open part of one item, from each part's newest attempt.
pub(crate) async fn item_draft_texts(
    connection: &mut SqliteConnection,
    history_id: &str,
    item_id: &str,
) -> Result<Vec<DraftText>, SessionLogStoreError> {
    item_draft_texts_for_repair(connection, history_id, item_id, &mut None).await
}

/// Keep the current draft's id on failure so recovery can name exactly what it left alone.
pub(crate) async fn item_draft_texts_for_repair(
    connection: &mut SqliteConnection,
    history_id: &str,
    item_id: &str,
    draft_id: &mut Option<String>,
) -> Result<Vec<DraftText>, SessionLogStoreError> {
    let rows = sqlx::query(
        "SELECT part_key, attempt, ordinal, captured_at, layout, text, cut, full_byte_len, \
                cut_head_byte_len, draft_row_id, encoding \
         FROM session_drafts \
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
    // Each part's text is folded with its cut, and handed out with the cut's full size.
    let mut parts: Vec<(DraftText, KeptDraftText)> = Vec::new();
    for row in &rows {
        *draft_id = Some(row.try_get("draft_row_id")?);
        let _: DraftEncoding = decode_kind(row.try_get("encoding")?)?;
        let part: DraftPart = decode_kind(row.try_get("part_key")?)?;
        let attempt = u32::try_from(row.try_get::<i64, _>(1)?)
            .map_err(|_| SessionLogStoreError::InvalidRow("attempt"))?;
        let revision = u64::try_from(row.try_get::<i64, _>(2)?)
            .map_err(|_| SessionLogStoreError::InvalidRow("ordinal"))?;
        let captured_at_ms: i64 = row.try_get(3)?;
        let stored = StoredDraftRow::read(row)?;
        if parts.last().is_none_or(|(current, _)| current.part != part) {
            parts.push((
                DraftText {
                    part,
                    attempt,
                    revision,
                    text: String::new(),
                    full_bytes: None,
                    captured_at_ms,
                },
                KeptDraftText {
                    text: String::new(),
                    cut: None,
                },
            ));
        }
        let Some((current, kept)) = parts.last_mut() else {
            continue;
        };
        apply_stored_row(kept, &stored)?;
        current.revision = revision;
        current.captured_at_ms = captured_at_ms;
    }
    *draft_id = None;
    Ok(parts
        .into_iter()
        .map(|(draft, kept)| DraftText {
            text: kept.text,
            full_bytes: kept.cut.map(|cut| cut.full_bytes),
            ..draft
        })
        .collect())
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
