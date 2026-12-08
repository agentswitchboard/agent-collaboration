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

/// `text` whole when it fits `max_bytes`, otherwise its kept start marked cut with its size.
pub(crate) fn bounded(text: &str, max_bytes: usize) -> BoundedText {
    if text.len() <= max_bytes {
        return BoundedText::whole(text);
    }
    let kept = prefix_within(text, max_bytes).to_owned();
    let full = DecimalCount::from(u64::try_from(text.len()).unwrap_or(u64::MAX));
    BoundedText::cut(kept.clone(), full).unwrap_or_else(|_| BoundedText::whole(kept))
}
