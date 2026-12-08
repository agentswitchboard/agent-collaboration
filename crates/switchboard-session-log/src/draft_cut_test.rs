use hegel::{TestCase, generators as gs};

use super::*;

/// The encoded size serde_json actually writes for `text` inside a JSON string.
fn serde_encoded_len(text: &str) -> u64 {
    let quoted = serde_json::to_string(text).expect("encode");
    u64::try_from(quoted.len()).expect("size") - 2
}

#[test]
fn a_text_part_over_its_limit_keeps_its_first_256_and_last_64_kib_on_character_boundaries() {
    // Three-byte characters, so a byte-indexed cut would land mid-character.
    let text = "語".repeat(150 * 1024);
    let full = u64::try_from(text.len()).expect("size");

    let kept = keep_within_limit(DraftPart::Text, text, full);

    let head_chars = usize::try_from(TEXT_HEAD / 3).expect("chars");
    let tail_chars = usize::try_from(TEXT_TAIL / 3).expect("chars");
    let expected: String = "語".repeat(head_chars) + &"語".repeat(tail_chars);
    assert_eq!(kept.full_bytes, Some(full));
    assert_eq!(kept.text, expected);
    assert!(serde_encoded_len(&kept.text) <= TEXT_HEAD + TEXT_TAIL);
}

#[test]
fn the_limit_is_measured_on_the_encoded_part_so_escaping_cannot_pass_it() {
    // 200 KiB of raw text that encodes to 400 KiB: every quote doubles.
    let text = "\"".repeat(200 * 1024);

    let kept = keep_within_limit(DraftPart::Text, text.clone(), 200 * 1024);

    assert!(serde_encoded_len(&text) > TEXT_LIMIT);
    assert_eq!(kept.full_bytes, Some(200 * 1024));
    assert_eq!(serde_encoded_len(&kept.text), TEXT_HEAD + TEXT_TAIL);
}

#[test]
fn running_tool_output_keeps_its_latest_16_kib() {
    let text = format!("{}{}", "old ".repeat(8 * 1024), "é".repeat(8 * 1024));
    let full = u64::try_from(text.len()).expect("size");

    let kept = keep_within_limit(DraftPart::ToolOutput, text, full);

    assert_eq!(kept.text, "é".repeat(8 * 1024));
    assert_eq!(kept.full_bytes, Some(full));
}

#[test]
fn a_text_within_its_limit_is_whole_unless_it_already_stands_for_a_longer_one() {
    let whole = keep_within_limit(DraftPart::Text, "short".to_owned(), 5);
    let already_cut = keep_within_limit(DraftPart::Text, "kept part".to_owned(), 1_000_000);

    assert_eq!(whole.full_bytes, None);
    assert_eq!(whole.text, "short");
    assert_eq!(already_cut.full_bytes, Some(1_000_000));
    assert_eq!(already_cut.text, "kept part");
}

#[hegel::test(test_cases = 60)]
fn a_cut_keeps_the_texts_true_start_and_end_within_the_encoded_limit(case: TestCase) {
    // Short pieces repeated, so the text crosses the limit while staying cheap to build.
    let piece = case.draw(gs::text().min_size(1).max_size(8));
    let repeats = case.draw(gs::integers::<usize>().min_value(1).max_value(120_000));
    let part = if case.draw(gs::booleans()) {
        DraftPart::Text
    } else {
        DraftPart::ToolOutput
    };
    let text = piece.repeat(repeats);
    let full = u64::try_from(text.len()).expect("size");

    let kept = keep_within_limit(part, text.clone(), full);

    let (head_budget, tail_budget) = match part {
        DraftPart::Text => (TEXT_HEAD, TEXT_TAIL),
        DraftPart::ToolOutput => (0, RUNNING_OUTPUT_KEPT),
    };
    if exceeds_limit(part, serde_encoded_len(&text)) {
        assert_eq!(kept.full_bytes, Some(full));
        assert!(serde_encoded_len(&kept.text) <= head_budget + tail_budget);
        let head = encoded_prefix(&text, head_budget);
        let tail = encoded_suffix(&text, tail_budget);
        assert!(text.starts_with(head) && text.ends_with(tail));
        assert_eq!(kept.text, format!("{head}{tail}"));
        // Nothing more of the true text would have fit at either end.
        let after_head = text
            .strip_prefix(head)
            .expect("the head is the text's start");
        if let Some(next) = after_head.chars().next() {
            assert!(serde_encoded_len(&format!("{head}{next}")) > head_budget);
        }
        let before_tail = text.strip_suffix(tail).expect("the tail is the text's end");
        if let Some(previous) = before_tail.chars().next_back() {
            assert!(serde_encoded_len(&format!("{previous}{tail}")) > tail_budget);
        }
    } else {
        assert_eq!(kept.full_bytes, None);
        assert_eq!(kept.text, text);
    }
}
