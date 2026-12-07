//! Cut an item's parts to the size caps of session-stream D22 and D47.
//!
//! Every cap is measured on the part's JSON encoding, so escaping cannot push an item
//! over its limit, and every cut keeps its full size or count. Cuts fall on UTF-8
//! character boundaries. The hub's last guard (an oversized notice) is not applied here.

use serde_json::Value;
use switchboard_session_payloads::{
    BoundedText, DecimalCount, FileChange, FileDiff, FileLocation, RawInput,
};

const KIB: usize = 1024;

/// A message's or thinking part's text keeps its first 256 KiB and last 64 KiB (D47).
pub(crate) const MESSAGE_TEXT_HEAD: usize = 256 * KIB;
pub(crate) const MESSAGE_TEXT_TAIL: usize = 64 * KIB;
/// A title keeps 1 KiB (D47).
pub(crate) const TITLE_CAP: usize = KIB;
/// A shell command, as shown, keeps 16 KiB (D47).
pub(crate) const COMMAND_CAP: usize = 16 * KIB;
/// Each touched file's path keeps 4 KiB (D47).
pub(crate) const PATH_CAP: usize = 4 * KIB;
/// Everything in an item other than its content: title, command, names, locations (D47).
pub(crate) const METADATA_BUDGET: usize = 64 * KIB;
/// What the hub adds when it stamps an item at the largest sizes it allows: a 256-byte
/// item, turn and group id, two orders and the first-seen time, with their keys.
pub(crate) const STAMPED_ENVELOPE_HEADROOM: usize = 2 * KIB;
/// A finished tool's output keeps its first 48 KiB and last 16 KiB (D22).
pub(crate) const FINISHED_OUTPUT_HEAD: usize = 48 * KIB;
pub(crate) const FINISHED_OUTPUT_TAIL: usize = 16 * KIB;
/// A running tool's output keeps its latest 16 KiB (D22).
pub(crate) const RUNNING_OUTPUT_TAIL: usize = 16 * KIB;
/// A tool's raw input is kept whole up to 64 KiB, or only its size (D22).
pub(crate) const RAW_INPUT_CAP: usize = 64 * KIB;
/// All diffs of one item together keep 192 KiB (D22).
pub(crate) const DIFF_BUDGET: usize = 192 * KIB;

/// The bytes a character takes inside a JSON string, as `serde_json` writes it.
const fn escaped_char_bytes(character: char) -> usize {
    match character {
        '"' | '\\' | '\u{08}' | '\u{0C}' | '\n' | '\r' | '\t' => 2,
        '\u{00}'..='\u{1F}' => 6,
        other => other.len_utf8(),
    }
}

/// The bytes `text` takes inside a JSON string, without its quotes.
pub(crate) fn encoded_text_bytes(text: &str) -> usize {
    text.chars().map(escaped_char_bytes).sum()
}

/// The longest start of `text` whose encoding fits `budget`.
fn head_within(text: &str, budget: usize) -> &str {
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
fn tail_within(text: &str, budget: usize) -> &str {
    let mut used = 0;
    for (index, character) in text.char_indices().rev() {
        used += escaped_char_bytes(character);
        if used > budget {
            return text.get(index + character.len_utf8()..).unwrap_or_default();
        }
    }
    text
}

fn full_size(text: &str) -> DecimalCount {
    DecimalCount::from(u64::try_from(text.len()).unwrap_or(u64::MAX))
}

/// `kept` is always part of `text`, so its size never exceeds the full size.
fn cut_text(kept: String, text: &str) -> BoundedText {
    BoundedText::cut(kept, full_size(text)).unwrap_or_else(|_| BoundedText::whole(String::new()))
}

/// `text` whole, or its start within `cap`, marked cut with its full size.
pub(crate) fn bounded_head(text: &str, cap: usize) -> BoundedText {
    if encoded_text_bytes(text) <= cap {
        return BoundedText::whole(text);
    }
    cut_text(head_within(text, cap).to_owned(), text)
}

/// `text` whole, or its end within `cap`, marked cut with its full size.
pub(crate) fn bounded_tail(text: &str, cap: usize) -> BoundedText {
    if encoded_text_bytes(text) <= cap {
        return BoundedText::whole(text);
    }
    cut_text(tail_within(text, cap).to_owned(), text)
}

/// `text` whole, or its start within `head` and its end within `tail`, marked cut.
pub(crate) fn bounded_head_and_tail(text: &str, head: usize, tail: usize) -> BoundedText {
    if encoded_text_bytes(text) <= head + tail {
        return BoundedText::whole(text);
    }
    let start = head_within(text, head);
    let end = tail_within(text.get(start.len()..).unwrap_or_default(), tail);
    cut_text([start, end].concat(), text)
}

/// A tool's raw input: absent, whole within its cap, or only its encoded size.
pub(crate) fn bounded_raw_input(input: Option<&Value>) -> RawInput {
    let Some(value) = input else {
        return RawInput::NotReported;
    };
    let bytes = serde_json::to_vec(value).map_or(usize::MAX, |encoded| encoded.len());
    if bytes <= RAW_INPUT_CAP {
        RawInput::Value {
            value: value.clone(),
        }
    } else {
        RawInput::TooLarge {
            bytes: DecimalCount::from(u64::try_from(bytes).unwrap_or(u64::MAX)),
        }
    }
}

fn encoded_diff_bytes(diff: &FileDiff) -> usize {
    match diff {
        FileDiff::Texts { old, new } => {
            old.as_deref().map_or(0, encoded_text_bytes) + encoded_text_bytes(new)
        }
        FileDiff::UnifiedPatch { patch } => encoded_text_bytes(patch),
        FileDiff::Cut { .. } => 0,
    }
}

fn diff_full_bytes(diff: &FileDiff) -> u64 {
    let bytes = match diff {
        FileDiff::Texts { old, new } => old.as_deref().map_or(0, str::len) + new.len(),
        FileDiff::UnifiedPatch { patch } => patch.len(),
        FileDiff::Cut { bytes } => return bytes.get(),
    };
    u64::try_from(bytes).unwrap_or(u64::MAX)
}

/// Files keep the agent's order and every file stays listed. Diffs are kept whole while
/// they fit the item's diff budget together; the first that does not fit and every one
/// after it keeps only its size (V19).
pub(crate) fn bounded_file_changes(changes: Vec<FileChange>) -> Vec<FileChange> {
    let mut used = 0usize;
    let mut over_budget = false;
    changes
        .into_iter()
        .map(|mut change| {
            if let Some(diff) = change.diff.take() {
                let bytes = encoded_diff_bytes(&diff);
                over_budget = over_budget || used.saturating_add(bytes) > DIFF_BUDGET;
                change.diff = Some(if over_budget {
                    FileDiff::Cut {
                        bytes: DecimalCount::from(diff_full_bytes(&diff)),
                    }
                } else {
                    used += bytes;
                    diff
                });
            }
            change
        })
        .collect()
}

/// Locations in the agent's order while they fit `budget`, each path cut to its cap, and
/// how many more the agent reported ("and N more").
pub(crate) fn bounded_locations(
    locations: impl IntoIterator<Item = (String, Option<u32>)>,
    budget: usize,
) -> (Vec<FileLocation>, Option<DecimalCount>) {
    let mut used = 0usize;
    let mut kept = Vec::new();
    let mut omitted = 0u64;
    for (path, line) in locations {
        let location = FileLocation {
            path: bounded_head(&path, PATH_CAP),
            line,
        };
        // The location's own encoding plus the comma that separates it from the next.
        let bytes = serde_json::to_vec(&location).map_or(usize::MAX, |encoded| encoded.len()) + 1;
        if omitted == 0 && used.saturating_add(bytes) <= budget {
            used += bytes;
            kept.push(location);
        } else {
            omitted += 1;
        }
    }
    (kept, (omitted > 0).then(|| DecimalCount::from(omitted)))
}

#[cfg(test)]
#[path = "item_size_bounds_test.rs"]
mod tests;
