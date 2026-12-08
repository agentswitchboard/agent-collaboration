use hegel::generators as gs;
use serde_json::json;
use switchboard_session_payloads::{FileChange, FileChangeKind, FileDiff, FileLocation, RawInput};

use super::{
    DIFF_BUDGET, FINISHED_OUTPUT_HEAD, FINISHED_OUTPUT_TAIL, KeptOutput, MESSAGE_TEXT_HEAD,
    MESSAGE_TEXT_TAIL, MessageTextSoFar, PATH_CAP, RAW_INPUT_CAP, RUNNING_OUTPUT_TAIL,
    bounded_file_changes, bounded_head, bounded_head_and_tail, bounded_raw_input, bounded_tail,
    encoded_text_bytes, locations_within,
};

fn location(path: &str, line: Option<u32>) -> FileLocation {
    FileLocation {
        path: bounded_head(path, PATH_CAP),
        line,
    }
}

fn serde_encoded(text: &str) -> usize {
    serde_json::to_string(text).expect("encode").len() - 2
}

/// Text drawn from characters whose encodings differ: escapes, controls, multibyte.
fn drawn_text(case: &hegel::TestCase) -> String {
    let alphabet = ['a', '"', '\\', '\n', '\u{1}', 'é', '中', '😀', '\u{7f}'];
    let length = usize::from(case.draw(gs::integers::<u16>().max_value(600)));
    (0..length)
        .map(|_| alphabet[usize::from(case.draw(gs::integers::<u8>().max_value(8)))])
        .collect()
}

#[hegel::test]
fn encoded_size_is_the_size_serde_json_writes(case: hegel::TestCase) {
    let text = drawn_text(&case);
    assert_eq!(encoded_text_bytes(&text), serde_encoded(&text));
}

/// A cut keeps the longest start and end that fit, never more than the cap once encoded,
/// splits no character, and records the full UTF-8 size.
#[hegel::test]
fn head_and_tail_cuts_keep_the_ends_within_the_encoded_cap(case: hegel::TestCase) {
    let text = drawn_text(&case);
    let head = usize::from(case.draw(gs::integers::<u16>().max_value(400)));
    let tail = usize::from(case.draw(gs::integers::<u16>().max_value(400)));

    let bounded = bounded_head_and_tail(&text, head, tail);

    if serde_encoded(&text) <= head + tail {
        assert!(!bounded.is_cut());
        assert_eq!(bounded.text(), text);
        return;
    }
    assert!(bounded.is_cut());
    assert_eq!(
        bounded.full_bytes().map(|bytes| bytes.get()),
        Some(text.len() as u64)
    );
    assert!(serde_encoded(bounded.text()) <= head + tail);
    // Oracle: the longest start that encodes within `head`, then the longest end of the
    // rest that encodes within `tail`, built one whole character at a time.
    let mut expected_head = String::new();
    for character in text.chars() {
        let longer = format!("{expected_head}{character}");
        if serde_encoded(&longer) > head {
            break;
        }
        expected_head = longer;
    }
    let rest = text.strip_prefix(&expected_head).expect("head is a prefix");
    let mut expected_tail = String::new();
    for character in rest.chars().rev() {
        let longer = format!("{character}{expected_tail}");
        if serde_encoded(&longer) > tail {
            break;
        }
        expected_tail = longer;
    }
    assert_eq!(bounded.text(), format!("{expected_head}{expected_tail}"));
}

#[hegel::test]
fn head_and_tail_only_cuts_fit_their_cap(case: hegel::TestCase) {
    let text = drawn_text(&case);
    let cap = usize::from(case.draw(gs::integers::<u16>().max_value(500)));
    for bounded in [bounded_head(&text, cap), bounded_tail(&text, cap)] {
        assert!(serde_encoded(bounded.text()) <= cap || !bounded.is_cut());
        assert_eq!(bounded.is_cut(), serde_encoded(&text) > cap);
    }
    assert!(text.starts_with(bounded_head(&text, cap).text()));
    assert!(text.ends_with(bounded_tail(&text, cap).text()));
}

#[test]
fn a_400_kib_reply_keeps_its_first_256_and_last_64_kib() {
    // Arrange: distinct start and end markers around escape-heavy filler.
    let text = format!("START{}END", "\"é".repeat(400 * 1024 / 3));

    // Act
    let bounded = bounded_head_and_tail(&text, MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL);

    // Assert
    assert!(bounded.text().starts_with("START") && bounded.text().ends_with("END"));
    assert!(serde_encoded(bounded.text()) <= MESSAGE_TEXT_HEAD + MESSAGE_TEXT_TAIL);
    assert!(serde_encoded(bounded.text()) > MESSAGE_TEXT_HEAD + MESSAGE_TEXT_TAIL - 8);
    assert_eq!(
        bounded.full_bytes().map(|bytes| bytes.get()),
        Some(text.len() as u64)
    );
}

fn change(index: usize, kib: usize) -> FileChange {
    FileChange {
        path: format!("src/file_{index}.rs"),
        change: FileChangeKind::Changed,
        diff: Some(FileDiff::Texts {
            old: Some("old\n".to_owned()),
            new: format!("{index}{}", "x".repeat(kib * 1024)),
        }),
    }
}

/// Five files whose diffs together exceed the budget: early diffs whole, the first that
/// does not fit and every one after keep only their size, and all five stay listed. A
/// build that budgets each file separately keeps all five whole and fails here; a build
/// that drops content fails on the kept diffs.
#[test]
fn five_large_diffs_share_one_budget_in_the_agents_order() {
    // Arrange: the fifth is small enough to fit on its own, but comes after a cut.
    let changes = vec![
        change(0, 60),
        change(1, 60),
        change(2, 60),
        change(3, 60),
        change(4, 1),
    ];

    // Act
    let bounded = bounded_file_changes(changes.clone());

    // Assert
    assert_eq!(bounded.len(), 5);
    for (index, (kept, original)) in bounded.iter().zip(&changes).enumerate() {
        assert_eq!(kept.path, original.path);
        assert_eq!(kept.change, original.change);
        if index < 3 {
            assert_eq!(kept.diff, original.diff, "diff {index} is kept whole");
        } else {
            let Some(FileDiff::Texts { old, new }) = &original.diff else {
                panic!("the arranged diff is a texts diff");
            };
            let full = (old.as_deref().map_or(0, str::len) + new.len()) as u64;
            assert!(
                matches!(kept.diff, Some(FileDiff::Cut { bytes }) if bytes.get() == full),
                "diff {index} keeps only its size"
            );
        }
    }
    let kept_bytes: usize = bounded
        .iter()
        .filter_map(|change| match &change.diff {
            Some(FileDiff::Texts { old, new }) => {
                Some(old.as_deref().map_or(0, serde_encoded) + serde_encoded(new))
            }
            _ => None,
        })
        .sum();
    assert!(kept_bytes <= DIFF_BUDGET);
}

#[test]
fn raw_input_is_kept_whole_or_reported_too_large_with_its_size() {
    // Arrange
    let small = json!({"command": "ls"});
    let large = json!({"content": "\"".repeat(RAW_INPUT_CAP)});

    // Act / Assert
    assert_eq!(bounded_raw_input(None), RawInput::NotReported);
    assert_eq!(
        bounded_raw_input(Some(&small)),
        RawInput::Value {
            value: small.clone()
        }
    );
    let encoded = serde_json::to_vec(&large).expect("encode").len() as u64;
    assert!(matches!(
        bounded_raw_input(Some(&large)),
        RawInput::TooLarge { bytes } if bytes.get() == encoded
    ));
}

#[test]
fn locations_are_kept_in_order_while_they_fit_and_the_rest_are_counted() {
    // Arrange: one path over its own cap, then more paths than the budget holds.
    let long_path = format!("deep/{}", "a".repeat(PATH_CAP * 2));
    let locations = std::iter::once(location(&long_path, Some(3)))
        .chain((0..100).map(|index| location(&format!("src/{index}.rs"), None)));
    // Room for the first path at its cap and some, not all, of the rest.
    let budget = 8 * 1024;

    // Act
    let (kept, omitted) = locations_within(locations, budget);

    // Assert
    let first = &kept[0];
    assert!(first.path.is_cut());
    assert!(serde_encoded(first.path.text()) <= PATH_CAP);
    assert_eq!(first.line, Some(3));
    assert!(
        kept[1..]
            .iter()
            .enumerate()
            .all(|(index, location)| location.path.text() == format!("src/{index}.rs"))
    );
    let kept_bytes: usize = kept
        .iter()
        .map(|location| serde_json::to_vec(location).expect("encode").len() + 1)
        .sum();
    assert!(kept_bytes <= budget);
    assert_eq!(omitted, 101 - kept.len() as u64);
}

/// A tool record keeps the locations that fit the whole metadata budget, and its body
/// fits those to a smaller budget: the result is what fitting all of them would give.
#[hegel::test]
fn fitting_kept_locations_again_equals_fitting_them_all(case: hegel::TestCase) {
    let count = usize::from(case.draw(gs::integers::<u8>().max_value(40)));
    let locations = (0..count)
        .map(|index| {
            let length = usize::from(case.draw(gs::integers::<u16>().max_value(300)));
            location(&format!("{index}{}", "p".repeat(length)), None)
        })
        .collect::<Vec<_>>();
    let larger = usize::from(case.draw(gs::integers::<u16>().max_value(6000)));
    let smaller = usize::from(case.draw(gs::integers::<u16>().max_value(6000))).min(larger);

    let (stored, stored_omitted) = locations_within(locations.clone(), larger);
    let (refit, refit_omitted) = locations_within(stored, smaller);

    assert_eq!(
        (refit, refit_omitted + stored_omitted),
        locations_within(locations, smaller)
    );
}

/// A message appended chunk by chunk, short or far past the D47 message cap, is cut
/// exactly as its whole text would be, with its full size.
#[hegel::test]
fn appended_message_text_is_cut_as_the_whole_text_would_be(case: hegel::TestCase) {
    let chunk_count = usize::from(case.draw(gs::integers::<u8>().max_value(6)));
    let chunks = (0..chunk_count)
        .map(|_| {
            let unit = drawn_text(&case);
            // Up to about 160 KiB encoded per chunk, so several chunks pass the cap.
            let repeats = usize::from(case.draw(gs::integers::<u16>().max_value(400)));
            unit.repeat(repeats)
        })
        .collect::<Vec<_>>();
    let mut appended = MessageTextSoFar::default();

    for chunk in &chunks {
        appended.append(chunk);
    }

    assert_eq!(
        appended.bounded(),
        bounded_head_and_tail(&chunks.concat(), MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL)
    );
}

/// What a record keeps of an output shows it running or finished exactly as the whole
/// output would, short or far past the finished cap.
#[hegel::test]
fn kept_output_shows_exactly_what_the_whole_output_shows(case: hegel::TestCase) {
    let unit = drawn_text(&case);
    let repeats = if unit.is_empty() {
        0
    } else {
        let target = usize::from(case.draw(gs::integers::<u16>().max_value(200)))
            * (FINISHED_OUTPUT_HEAD + FINISHED_OUTPUT_TAIL)
            / 100;
        target / serde_encoded(&unit).max(1) + 1
    };
    let output = unit.repeat(repeats);

    let kept = KeptOutput::keep(&output);

    assert_eq!(
        kept.finished(),
        bounded_head_and_tail(&output, FINISHED_OUTPUT_HEAD, FINISHED_OUTPUT_TAIL)
    );
    assert_eq!(kept.running(), bounded_tail(&output, RUNNING_OUTPUT_TAIL));
    assert!(kept.kept_bytes() <= output.len());
}
