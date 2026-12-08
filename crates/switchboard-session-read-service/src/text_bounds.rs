//! Text kept to a byte bound without splitting a character.

use switchboard_session_payloads::{BoundedText, DecimalCount};

/// The longest prefix of `text` of at most `max_bytes` that ends on a character boundary.
pub(crate) fn prefix_within(text: &str, max_bytes: usize) -> &str {
    let mut end = max_bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

/// The longest suffix of `text` of at most `max_bytes` that starts on a character boundary.
pub(crate) fn suffix_within(text: &str, max_bytes: usize) -> &str {
    let mut start = text.len().saturating_sub(max_bytes);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text.get(start..).unwrap_or_default()
}

/// `text` whole when it fits `max_bytes`, otherwise its kept start marked cut with its size.
pub(crate) fn bounded(text: &str, max_bytes: usize) -> BoundedText {
    if text.len() <= max_bytes {
        return BoundedText::whole(text);
    }
    cut(prefix_within(text, max_bytes), text.len())
}

/// `text` whole when it fits `max_bytes`, otherwise its newest `max_bytes` marked cut with
/// its full size, so a reader knows the kept text ends where the whole text ends (D22).
pub(crate) fn bounded_tail(text: &str, max_bytes: usize) -> BoundedText {
    if text.len() <= max_bytes {
        return BoundedText::whole(text);
    }
    cut(suffix_within(text, max_bytes), text.len())
}

fn cut(kept: &str, full_len: usize) -> BoundedText {
    let full = DecimalCount::from(u64::try_from(full_len).unwrap_or(u64::MAX));
    BoundedText::cut(kept.to_owned(), full).unwrap_or_else(|_| BoundedText::whole(kept))
}
