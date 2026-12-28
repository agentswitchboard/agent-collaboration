//! JSON text budgets shared by live items, saved messages and history pages (D47).
use crate::{BoundedText, DecimalCount};

const KIB: usize = 1024;

/// A message's or thinking part's text keeps its first 256 KiB and last 64 KiB (D47).
pub const MESSAGE_TEXT_HEAD: usize = 256 * KIB;
pub const MESSAGE_TEXT_TAIL: usize = 64 * KIB;
/// The bytes a character takes inside a JSON string, as `serde_json` writes it.
const fn escaped_char_bytes(character: char) -> usize {
    match character {
        '"' | '\\' | '\u{08}' | '\u{0C}' | '\n' | '\r' | '\t' => 2,
        '\u{00}'..='\u{1F}' => 6,
        other => other.len_utf8(),
    }
}

/// The bytes `text` takes inside a JSON string, without its quotes.
#[must_use]
pub fn encoded_text_bytes(text: &str) -> usize {
    text.chars().map(escaped_char_bytes).sum()
}

/// The longest start of `text` whose encoding fits `budget`.
#[must_use]
pub fn head_within(text: &str, budget: usize) -> &str {
    let mut used = 0;
    for (index, character) in text.char_indices() {
        used += escaped_char_bytes(character);
        if used > budget {
            return text.get(..index).unwrap_or_default();
        }
    }
    text
}

/// The longest end of `text` whose encoding fits `budget`.
#[must_use]
pub fn tail_within(text: &str, budget: usize) -> &str {
    let mut used = 0;
    for (index, character) in text.char_indices().rev() {
        used += escaped_char_bytes(character);
        if used > budget {
            return text.get(index + character.len_utf8()..).unwrap_or_default();
        }
    }
    text
}

#[must_use]
pub fn full_size(text: &str) -> DecimalCount {
    DecimalCount::from(u64::try_from(text.len()).unwrap_or(u64::MAX))
}

/// `kept` is always part of `text`, so its size never exceeds the full size.
fn cut_text(kept: String, text: &str) -> BoundedText {
    BoundedText::cut(kept, full_size(text)).unwrap_or_else(|_| BoundedText::whole(String::new()))
}

/// `text` whole, or its start within `cap`, marked cut with its full size.
#[must_use]
pub fn bounded_head(text: &str, cap: usize) -> BoundedText {
    if encoded_text_bytes(text) <= cap {
        return BoundedText::whole(text);
    }
    cut_text(head_within(text, cap).to_owned(), text)
}

/// `text` whole, or its end within `cap`, marked cut with its full size.
#[must_use]
pub fn bounded_tail(text: &str, cap: usize) -> BoundedText {
    if encoded_text_bytes(text) <= cap {
        return BoundedText::whole(text);
    }
    cut_text(tail_within(text, cap).to_owned(), text)
}

/// `text` whole, or its start within `head` and its end within `tail`, marked cut.
#[must_use]
pub fn bounded_head_and_tail(text: &str, head: usize, tail: usize) -> BoundedText {
    if encoded_text_bytes(text) <= head.saturating_add(tail) {
        return BoundedText::whole(text);
    }
    let start = head_within(text, head);
    let end = tail_within(text.get(start.len()..).unwrap_or_default(), tail);
    cut_text([start, end].concat(), text)
}

/// The same UTF-8 prefix labels a prompt while waiting and after placement.
#[must_use]
pub fn bounded_display_alias(alias: &str) -> String {
    alias
        .get(..alias.floor_char_boundary(256))
        .unwrap_or_default()
        .to_owned()
}
