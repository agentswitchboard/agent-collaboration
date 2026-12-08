use hegel::{TestCase, generators as gs};

use super::*;

/// The encoded size serde_json actually writes for `text` inside a JSON string.
fn serde_encoded_len(text: &str) -> u64 {
    let quoted = serde_json::to_string(text).expect("encode");
    u64::try_from(quoted.len()).expect("size") - 2
}

fn size(text: &str) -> u64 {
    u64::try_from(text.len()).expect("size")
}

#[test]
fn a_text_part_over_its_limit_keeps_its_first_256_and_last_64_kib_on_character_boundaries() {
    // Three-byte characters, so a byte-indexed cut would land mid-character.
    let text = "語".repeat(150 * 1024);
    let full = size(&text);

    let kept = keep_within_limit(DraftPart::Text, text);

    let head_chars = usize::try_from(TEXT_HEAD / 3).expect("chars");
    let tail_chars = usize::try_from(TEXT_TAIL / 3).expect("chars");
    let expected: String = "語".repeat(head_chars) + &"語".repeat(tail_chars);
    assert_eq!(
        kept.cut,
        Some(DraftCut {
            full_bytes: full,
            head_bytes: u64::try_from(head_chars * 3).expect("size"),
        })
    );
    assert_eq!(kept.text, expected);
    assert!(serde_encoded_len(&kept.text) <= TEXT_HEAD + TEXT_TAIL);
}

#[test]
fn the_limit_is_measured_on_the_encoded_part_so_escaping_cannot_pass_it() {
    // 200 KiB of raw text that encodes to 400 KiB: every quote doubles.
    let text = "\"".repeat(200 * 1024);

    let kept = keep_within_limit(DraftPart::Text, text.clone());

    assert!(serde_encoded_len(&text) > TEXT_LIMIT);
    assert_eq!(kept.cut.map(|cut| cut.full_bytes), Some(200 * 1024));
    assert_eq!(serde_encoded_len(&kept.text), TEXT_HEAD + TEXT_TAIL);
}

#[test]
fn running_tool_output_keeps_its_latest_16_kib() {
    let text = format!("{}{}", "old ".repeat(8 * 1024), "é".repeat(8 * 1024));
    let full = size(&text);

    let kept = keep_within_limit(DraftPart::ToolOutput, text);

    assert_eq!(kept.text, "é".repeat(8 * 1024));
    assert_eq!(
        kept.cut,
        Some(DraftCut {
            full_bytes: full,
            head_bytes: 0
        })
    );
}

#[test]
fn a_text_within_its_limit_is_kept_whole_and_not_cut() {
    let whole = keep_within_limit(DraftPart::Text, "short".to_owned());

    assert_eq!(whole.cut, None);
    assert_eq!(whole.text, "short");
}

#[test]
fn appending_to_a_cut_text_never_moves_bytes_of_its_end_into_its_start() {
    // The start stops one byte short of 256 KiB because the next character takes three; a
    // recut of the kept text would count one ASCII byte of the end as start.
    let text = "語".repeat(90_000) + &"x".repeat(65_536);
    let kept = keep_within_limit(DraftPart::Text, text.clone());
    let cut = kept.cut.expect("cut");

    let extended = extend_cut(DraftPart::Text, &kept.text, cut, "!!");

    let whole = format!("{text}!!");
    assert_eq!(extended, keep_within_limit(DraftPart::Text, whole));
    assert_eq!(size(&extended.text), 327_679);
    assert_eq!(extended.text.matches('x').count(), 65_534);
    assert_eq!(extended.cut.map(|cut| cut.full_bytes), Some(335_538));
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
    let full = size(&text);

    let kept = keep_within_limit(part, text.clone());

    let (head_budget, tail_budget) = kept_budgets(part);
    if exceeds_limit(part, serde_encoded_len(&text)) {
        let cut = kept.cut.expect("cut");
        assert_eq!(cut.full_bytes, full);
        assert!(serde_encoded_len(&kept.text) <= head_budget + tail_budget);
        let head = encoded_prefix(&text, head_budget);
        let tail = encoded_suffix(&text, tail_budget);
        assert!(text.starts_with(head) && text.ends_with(tail));
        assert_eq!(kept.text, format!("{head}{tail}"));
        assert_eq!(cut.head_bytes, size(head));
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
        assert_eq!(kept.cut, None);
        assert_eq!(kept.text, text);
    }
}

/// Replace, then Appends, as a journal saves them: extending each cut keeps exactly what a cut
/// of the whole text so far keeps, whatever the widths at the start's boundary.
#[hegel::test(test_cases = 60)]
fn extending_a_cut_keeps_what_cutting_the_whole_text_keeps(case: TestCase) {
    let start_piece = case.draw(gs::text().min_size(1).max_size(4));
    let end_piece = case.draw(gs::text().min_size(1).max_size(4));
    let start_repeats = case.draw(gs::integers::<usize>().min_value(1).max_value(110_000));
    let end_repeats = case.draw(gs::integers::<usize>().min_value(0).max_value(70_000));
    let appends = case.draw(gs::vecs(gs::text().max_size(40)).min_size(1).max_size(6));
    let part = if case.draw(gs::booleans()) {
        DraftPart::Text
    } else {
        DraftPart::ToolOutput
    };
    let mut whole = start_piece.repeat(start_repeats) + &end_piece.repeat(end_repeats);
    let mut kept = keep_within_limit(part, whole.clone());

    for appended in appends {
        let Some(cut) = kept.cut else {
            // Not cut yet: the journal saves the whole text, so there is nothing to extend.
            whole.push_str(&appended);
            kept = keep_within_limit(part, whole.clone());
            continue;
        };
        whole.push_str(&appended);
        kept = extend_cut(part, &kept.text, cut, &appended);

        assert_eq!(kept, keep_within_limit(part, whole.clone()));
    }
}
