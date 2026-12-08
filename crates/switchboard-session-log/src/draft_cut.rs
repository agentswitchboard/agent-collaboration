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

/// A part's text as the journal keeps it: whole, or cut with the full UTF-8 size.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct KeptDraftText {
    pub(crate) text: String,
    /// `Some` exactly when the text was cut: the full UTF-8 size of the text it stands for.
    pub(crate) full_bytes: Option<u64>,
}

/// Holds `text`, which stands for a text of `full_bytes` UTF-8 bytes, within `part`'s limit.
/// A text already cut (`full_bytes` above its own size) stays marked cut.
pub(crate) fn keep_within_limit(part: DraftPart, text: String, full_bytes: u64) -> KeptDraftText {
    let kept = match part {
        DraftPart::Text if encoded_len(&text) > TEXT_LIMIT => {
            let head = encoded_prefix(&text, TEXT_HEAD);
            let tail = encoded_suffix(&text, TEXT_TAIL);
            let mut kept = String::with_capacity(head.len() + tail.len());
            kept.push_str(head);
            kept.push_str(tail);
            kept
        }
        DraftPart::ToolOutput if encoded_len(&text) > RUNNING_OUTPUT_KEPT => {
            encoded_suffix(&text, RUNNING_OUTPUT_KEPT).to_owned()
        }
        DraftPart::Text | DraftPart::ToolOutput => text,
    };
    let kept_bytes = u64::try_from(kept.len()).unwrap_or(u64::MAX);
    let full_bytes = full_bytes.max(kept_bytes);
    KeptDraftText {
        full_bytes: (full_bytes > kept_bytes).then_some(full_bytes),
        text: kept,
    }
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
