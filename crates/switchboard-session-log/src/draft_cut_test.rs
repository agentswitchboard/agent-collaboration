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

/// The paths through cutting and extending a draft that the extension campaign must reach.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum CutPath {
    /// The whole history stayed within its limit and was kept whole.
    UncutWhole,
    /// A Replace of the whole text crossed the limit and was cut for the first time.
    FirstCutReplace,
    /// An Append extended a text already cut.
    AppendAfterCut,
    /// A cut text's start stopped short of its budget: the next character was wider than the
    /// room left.
    MultibyteHeadBoundary,
    /// Running tool output was cut to its latest bytes.
    RunningToolOutput,
}

impl CutPath {
    const ALL: [Self; 5] = [
        Self::UncutWhole,
        Self::FirstCutReplace,
        Self::AppendAfterCut,
        Self::MultibyteHeadBoundary,
        Self::RunningToolOutput,
    ];
}

/// How many cases of a campaign reached each path, counted only once a case's own assertions
/// have passed, and checked when the campaign ends.
#[derive(Default)]
struct ReachTracker(std::sync::Mutex<std::collections::BTreeMap<CutPath, usize>>);

impl ReachTracker {
    fn record(&self, reached: std::collections::BTreeSet<CutPath>) {
        let mut counts = self.0.lock().expect("reach counts");
        for path in reached {
            *counts.entry(path).or_default() += 1;
        }
    }

    /// Records the campaign's reach in the test's output, then fails on any path it missed.
    fn assert_every_path_reached(&self) {
        let counts = self.0.lock().expect("reach counts");
        eprintln!("campaign reach (cases per path): {counts:?}");
        let missed: Vec<CutPath> = CutPath::ALL
            .into_iter()
            .filter(|path| !counts.contains_key(path))
            .collect();
        assert!(
            missed.is_empty(),
            "the campaign never reached {missed:?}; it reached {counts:?}"
        );
    }
}

/// The shape of a cut just made: whose budget it was cut to, and whether its start stopped
/// short of that budget.
fn note_cut(
    reached: &mut std::collections::BTreeSet<CutPath>,
    part: DraftPart,
    kept: &KeptDraftText,
) {
    let Some(cut) = kept.cut else {
        return;
    };
    let (head_budget, _tail_budget) = kept_budgets(part);
    let head = kept
        .text
        .get(..usize::try_from(cut.head_bytes).expect("head size"))
        .expect("the kept start ends on a character boundary");
    match part {
        DraftPart::ToolOutput => {
            reached.insert(CutPath::RunningToolOutput);
        }
        DraftPart::Text if serde_encoded_len(head) < head_budget => {
            reached.insert(CutPath::MultibyteHeadBoundary);
        }
        DraftPart::Text => {}
    }
}

/// Replace, then Appends, as a journal saves them: extending each cut keeps exactly what a cut
/// of the whole text so far keeps, whatever the widths at the start's boundary. Each of the 60
/// cases counts the paths it reached, and the campaign fails if any path went unreached.
#[test]
fn extending_a_cut_keeps_what_cutting_the_whole_text_keeps() {
    let reach = ReachTracker::default();

    hegel::Hegel::new(|case: TestCase| reach.record(extend_and_compare(&case)))
        .settings(hegel::Settings::new().test_cases(60))
        .run();

    reach.assert_every_path_reached();
}

/// One generated history of a part: a Replace of its start, then Appends. Returns the paths it
/// reached once every assertion has passed.
fn extend_and_compare(case: &TestCase) -> std::collections::BTreeSet<CutPath> {
    let part = if case.draw(gs::booleans()) {
        DraftPart::Text
    } else {
        DraftPart::ToolOutput
    };
    let (head_budget, tail_budget) = kept_budgets(part);
    let limit = usize::try_from(head_budget + tail_budget).expect("limit");
    // Half the starts are one three-byte character repeated: 256 KiB is not a multiple of
    // three, so a text cut from it always ends its start one character short of the budget.
    let start_piece = if case.draw(gs::booleans()) {
        let code_point = case.draw(gs::integers::<u32>().min_value(0x800).max_value(0xD7FF));
        char::from_u32(code_point)
            .expect("a three-byte character")
            .to_string()
    } else {
        case.draw(gs::text().min_size(1).max_size(4))
    };
    // The start's size is drawn on either side of the part's limit, so both a text that is
    // never cut and one cut by its first Replace are common.
    let start_bytes = if case.draw(gs::booleans()) {
        case.draw(
            gs::integers::<usize>()
                .min_value(limit + 1)
                .max_value(limit + 120_000),
        )
    } else {
        case.draw(gs::integers::<usize>().min_value(1).max_value(limit / 2))
    };
    let end_piece = case.draw(gs::text().min_size(1).max_size(4));
    let end_repeats = case.draw(gs::integers::<usize>().min_value(0).max_value(4_000));
    let appends = case.draw(gs::vecs(gs::text().max_size(40)).min_size(1).max_size(6));
    let mut reached = std::collections::BTreeSet::new();
    let mut whole = start_piece.repeat(start_bytes.div_ceil(start_piece.len()))
        + &end_piece.repeat(end_repeats);
    let mut kept = keep_within_limit(part, whole.clone());
    if kept.cut.is_some() {
        reached.insert(CutPath::FirstCutReplace);
        note_cut(&mut reached, part, &kept);
    }

    for appended in appends {
        let Some(cut) = kept.cut else {
            // Not cut yet: the journal saves the whole text, so there is nothing to extend.
            whole.push_str(&appended);
            kept = keep_within_limit(part, whole.clone());
            if kept.cut.is_some() {
                reached.insert(CutPath::FirstCutReplace);
                note_cut(&mut reached, part, &kept);
            }
            continue;
        };
        whole.push_str(&appended);
        kept = extend_cut(part, &kept.text, cut, &appended);

        assert_eq!(kept, keep_within_limit(part, whole.clone()));
        reached.insert(CutPath::AppendAfterCut);
        note_cut(&mut reached, part, &kept);
    }
    if kept.cut.is_none() {
        assert_eq!(kept.text, whole, "an uncut text is kept whole");
        reached.insert(CutPath::UncutWhole);
    }
    reached
}
