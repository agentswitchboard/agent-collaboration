//! Reads the journal's stored rows back into each open part's text so far.

use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use super::{DraftText, byte_len, fold_draft_rows};
use crate::{
    SessionLogStoreError,
    draft_cut::{DraftCut, KeptDraftText},
    schema::{DraftEncoding, DraftLayout, DraftPart, decode_kind},
    session_rows::{reported_row_id, stored_count, stored_flag},
};

/// One stored draft row's layout, text and cut, checked against each other.
pub(super) struct StoredDraftRow<'row> {
    layout: DraftLayout,
    text: &'row str,
    cut: Option<DraftCut>,
}

impl<'row> StoredDraftRow<'row> {
    /// Reads `layout, text, cut, full_byte_len, cut_head_byte_len` from five columns
    /// starting at `first`.
    pub(super) fn read(row: &'row SqliteRow, first: usize) -> Result<Self, SessionLogStoreError> {
        let layout: DraftLayout = decode_kind(row.try_get(first)?)?;
        let text: &str = row.try_get(first + 1)?;
        let is_cut = stored_flag(row.try_get(first + 2)?, "session_drafts.cut")?;
        let full: Option<i64> = row.try_get(first + 3)?;
        let head: Option<i64> = row.try_get(first + 4)?;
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
pub(super) fn apply_stored_row(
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

/// Folds one stored row onto the last part, or begins the part it names.
fn fold_draft_row(
    parts: &mut Vec<(DraftText, KeptDraftText)>,
    row: &SqliteRow,
) -> Result<(), SessionLogStoreError> {
    let part: DraftPart = decode_kind(row.try_get(0)?)?;
    let attempt = u32::try_from(row.try_get::<i64, _>(1)?)
        .map_err(|_| SessionLogStoreError::InvalidRow("attempt"))?;
    let revision = u64::try_from(row.try_get::<i64, _>(2)?)
        .map_err(|_| SessionLogStoreError::InvalidRow("ordinal"))?;
    let captured_at_ms: i64 = row.try_get(3)?;
    // Text in an encoding this Router does not read stays for one that does.
    let _: DraftEncoding = decode_kind(row.try_get("encoding")?)?;
    let stored = StoredDraftRow::read(row, 4)?;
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
        return Ok(());
    };
    apply_stored_row(kept, &stored)?;
    current.revision = revision;
    current.captured_at_ms = captured_at_ms;
    Ok(())
}

/// Why an item's drafts could not be read, and which row was at fault when it was one row.
pub(crate) struct DraftReadFailure {
    pub(crate) draft_row_id: Option<String>,
    pub(crate) error: SessionLogStoreError,
}

/// The text so far of every open part of one item, from each part's newest attempt.
pub(crate) async fn item_draft_texts(
    connection: &mut SqliteConnection,
    history_id: &str,
    item_id: &str,
) -> Result<Vec<DraftText>, DraftReadFailure> {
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
    .map_err(|error| DraftReadFailure {
        draft_row_id: None,
        error: SessionLogStoreError::from_sqlx(error),
    })?;
    // Each part's text is folded with its cut, and handed out with the cut's full size.
    let mut parts: Vec<(DraftText, KeptDraftText)> = Vec::new();
    for row in &rows {
        fold_draft_row(&mut parts, row).map_err(|error| DraftReadFailure {
            draft_row_id: Some(reported_row_id(row, "draft_row_id")),
            error,
        })?;
    }
    Ok(parts
        .into_iter()
        .map(|(draft, kept)| DraftText {
            text: kept.text,
            full_bytes: kept.cut.map(|cut| cut.full_bytes),
            ..draft
        })
        .collect())
}
