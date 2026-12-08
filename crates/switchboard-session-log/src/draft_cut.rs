//! A draft part held within the item size limits (D22, R32, D47, R46).
//!
//! Each limit is measured on the part as it is encoded in an item (a JSON string), so escaping
//! can never push a saved item past its frame. A message's or thinking part's text over
//! 320 KiB keeps its first 256 KiB and its last 64 KiB; a running tool's output keeps its
//! latest 16 KiB. A cut always says it was cut and keeps the full UTF-8 size of the text it
//! stands for. Every cut falls on a character boundary.

use crate::schema::DraftPart;

/// A text part's limit, and the parts of it a cut keeps (R32, D47).
const TEXT_LIMIT: u64 = 320 * 1024;
const TEXT_HEAD: u64 = 256 * 1024;
const TEXT_TAIL: u64 = 64 * 1024;
/// A running tool's output keeps its latest 16 KiB (D22).
const RUNNING_OUTPUT_KEPT: u64 = 16 * 1024;

/// A part's text as the journal keeps it: whole, or cut.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct KeptDraftText {
    pub(crate) text: String,
    /// `Some` exactly when the text was cut.
    pub(crate) cut: Option<DraftCut>,
}

/// Where a cut text stands in the text it was cut from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DraftCut {
    /// The full UTF-8 size of the text it stands for.
    pub(crate) full_bytes: u64,
    /// How many bytes of the kept text are the true start; the rest is the true end. Once
    /// cut, the start never changes: later text only moves the end.
    pub(crate) head_bytes: u64,
}

/// Holds the whole `text` within `part`'s limit.
pub(crate) fn keep_within_limit(part: DraftPart, text: String) -> KeptDraftText {
    let (head_budget, tail_budget) = kept_budgets(part);
    if !exceeds_limit(part, encoded_len(&text)) {
        return KeptDraftText { text, cut: None };
    }
    let head = encoded_prefix(&text, head_budget);
    let tail = encoded_suffix(&text, tail_budget);
    let mut kept = String::with_capacity(head.len() + tail.len());
    kept.push_str(head);
    kept.push_str(tail);
    KeptDraftText {
        cut: Some(DraftCut {
            full_bytes: byte_len(&text),
            head_bytes: byte_len(head),
        }),
        text: kept,
    }
}

/// Adds `appended` to a text already cut: its kept start stays exactly as it is, and only its
/// kept end rolls on across the old end and the new text. The result is what
/// [`keep_within_limit`] keeps of the whole text, without the whole text.
pub(crate) fn extend_cut(
    part: DraftPart,
    text: &str,
    cut: DraftCut,
    appended: &str,
) -> KeptDraftText {
    let (_, tail_budget) = kept_budgets(part);
    let split = usize::try_from(cut.head_bytes).unwrap_or(usize::MAX);
    let (head, old_tail) = text.split_at_checked(split).unwrap_or(("", text));
    let mut tail_source = String::with_capacity(old_tail.len() + appended.len());
    tail_source.push_str(old_tail);
    tail_source.push_str(appended);
    let tail = encoded_suffix(&tail_source, tail_budget);
    let mut kept = String::with_capacity(head.len() + tail.len());
    kept.push_str(head);
    kept.push_str(tail);
    KeptDraftText {
        cut: Some(DraftCut {
            full_bytes: cut.full_bytes.saturating_add(byte_len(appended)),
            head_bytes: cut.head_bytes,
        }),
        text: kept,
    }
}

/// The encoded bytes a cut keeps of `part`'s true start and true end.
const fn kept_budgets(part: DraftPart) -> (u64, u64) {
    match part {
        DraftPart::Text => (TEXT_HEAD, TEXT_TAIL),
        DraftPart::ToolOutput => (0, RUNNING_OUTPUT_KEPT),
    }
}

fn byte_len(text: &str) -> u64 {
    u64::try_from(text.len()).unwrap_or(u64::MAX)
}

/// Whether text of this encoded size passes `part`'s limit.
pub(crate) fn exceeds_limit(part: DraftPart, text_encoded_len: u64) -> bool {
    text_encoded_len > limit(part)
}

/// Whether text of `raw_bytes` UTF-8 bytes could pass `part`'s limit once encoded: no
/// character encodes to more than six bytes per byte it takes.
pub(crate) fn may_exceed_limit(part: DraftPart, raw_bytes: u64) -> bool {
    raw_bytes.saturating_mul(6) > limit(part)
}

const fn limit(part: DraftPart) -> u64 {
    match part {
        DraftPart::Text => TEXT_LIMIT,
        DraftPart::ToolOutput => RUNNING_OUTPUT_KEPT,
    }
}

/// The bytes `text` takes inside a JSON string, as serde_json writes it.
pub(crate) fn encoded_len(text: &str) -> u64 {
    text.chars().map(encoded_char_len).sum()
}

fn encoded_char_len(character: char) -> u64 {
    match character {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        control if u32::from(control) < 0x20 => 6,
        other => u64::try_from(other.len_utf8()).unwrap_or(4),
    }
}

/// The longest start of `text` whose encoded size is at most `budget`.
fn encoded_prefix(text: &str, budget: u64) -> &str {
    let mut used = 0;
    for (index, character) in text.char_indices() {
        used += encoded_char_len(character);
        if used > budget {
            return text.get(..index).unwrap_or_default();
        }
    }
    text
}

/// The longest end of `text` whose encoded size is at most `budget`.
fn encoded_suffix(text: &str, budget: u64) -> &str {
    let mut used = 0;
    for (index, character) in text.char_indices().rev() {
        used += encoded_char_len(character);
        if used > budget {
            return text.get(index + character.len_utf8()..).unwrap_or_default();
        }
    }
    text
}

#[cfg(test)]
#[path = "draft_cut_test.rs"]
mod tests;
