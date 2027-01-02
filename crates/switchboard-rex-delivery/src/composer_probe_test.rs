//! `tests/screens` holds what Rex answered for the real programs: Claude Code 2.1.358, Codex
//! 0.179.0, Antigravity CLI 1.6.4 and Cursor Agent 2026.12.15, in Rex 1.0.2-preview.3.
use super::{ComposerState, RexInteractiveHarness as Harness, RexNudgeKind, probe_composer};
use hegel::generators as gs;
use std::{collections::BTreeSet, fs, path::PathBuf};

const EMPTY: ComposerState = ComposerState::Empty;
const TYPED: ComposerState = ComposerState::NonEmpty;
const OTHER: ComposerState = ComposerState::Unrecognized;
const WORKS: ComposerState = ComposerState::ProgramWorking;
const OURS: ComposerState = ComposerState::HoldsOurLine(RexNudgeKind::Inbox);

fn screens(harness: Harness) -> (&'static str, Vec<(&'static str, ComposerState)>) {
    match harness {
        Harness::Claude => (
            "claude",
            vec![
                ("empty", EMPTY),
                ("suggestion", EMPTY),
                ("unfocused", EMPTY),
                ("renamed-chat", EMPTY),
                ("working", EMPTY),
                ("working-with-queued-message", EMPTY),
                ("vim-insert-light-statusline", EMPTY),
                ("vim-normal-light-statusline", EMPTY),
                ("narrow", EMPTY),
                ("wide", EMPTY),
                ("draft", TYPED),
                ("draft-cursor-at-start", TYPED),
                ("one-letter-cursor-at-start", TYPED),
                ("draft-of-two-lines", TYPED),
                ("pasted-block", TYPED),
                ("command-menu", TYPED),
                ("mention-menu", TYPED),
                ("working-with-draft", TYPED),
                ("narrow-draft", TYPED),
                ("shell-mode", OTHER),
                ("history-search", OTHER),
                ("question", OTHER),
                ("permission", OTHER),
                ("model-picker", OTHER),
                ("transcript", OTHER),
                // Looks like the chat's own line, but starts a new session.
                ("list-of-sessions", OTHER),
            ],
        ),
        Harness::Codex => (
            "codex",
            vec![
                ("empty", EMPTY),
                ("working", EMPTY),
                ("coloured-band", EMPTY),
                ("coloured-band-working", EMPTY),
                ("coloured-band-with-queued-message", EMPTY),
                ("narrow", EMPTY),
                ("wide", EMPTY),
                ("draft", TYPED),
                ("draft-cursor-at-start", TYPED),
                ("one-letter-cursor-at-start", TYPED),
                ("draft-of-two-lines", TYPED),
                ("command-menu", TYPED),
                ("mention-menu", TYPED),
                ("working-with-draft", TYPED),
                ("narrow-draft", TYPED),
                ("pasted-block", TYPED),
                ("shell-mode", OTHER),
                // The empty line stays on screen while the keys go to the search.
                ("history-search", OTHER),
                ("permission", OTHER),
                ("model-picker", OTHER),
                ("list-of-sessions", OTHER),
            ],
        ),
        Harness::Antigravity => (
            "antigravity",
            vec![
                ("empty", EMPTY),
                ("working", EMPTY),
                ("working-with-queued-message", EMPTY),
                ("narrow", EMPTY),
                ("wide", EMPTY),
                ("draft", TYPED),
                ("draft-cursor-at-start", TYPED),
                ("one-letter-cursor-at-start", TYPED),
                ("draft-of-two-lines", TYPED),
                ("command-menu", TYPED),
                ("working-with-draft", TYPED),
                ("narrow-draft", TYPED),
                ("shell-mode", OTHER),
                ("help", OTHER),
                ("artifacts-panel", OTHER),
                // Our Enter would give the first answer: "Yes, run command".
                ("permission", OTHER),
                ("question", OTHER),
                ("model-picker", OTHER),
                ("first-run-consent", OTHER),
            ],
        ),
        Harness::Cursor => (
            "cursor",
            vec![
                ("empty", EMPTY),
                ("unfocused", EMPTY),
                ("plan-mode", EMPTY),
                ("narrow", EMPTY),
                ("wide", EMPTY),
                ("working", WORKS),
                ("our-line", OURS),
                ("working-with-our-line", WORKS),
                ("draft", TYPED),
                ("draft-cursor-at-start", TYPED),
                ("one-letter-cursor-at-start", TYPED),
                ("unfocused-one-letter", TYPED),
                ("draft-of-two-lines", TYPED),
                ("narrow-draft", TYPED),
                ("shell-mode", OTHER),
                ("help", OTHER),
                ("command-menu", OTHER),
                // Narrow: the two characters of the turning sign stand one below the other.
                ("command-menu-working", WORKS),
                ("our-line-after-error", OTHER),
                ("narrow-working", OTHER),
                // The empty line stays on screen while the keys go to the picker.
                ("model-picker", OTHER),
            ],
        ),
    }
}

#[test]
fn every_recorded_screen_is_judged_as_what_it_was() {
    let mut wrong = Vec::new();
    for harness in [
        Harness::Claude,
        Harness::Codex,
        Harness::Antigravity,
        Harness::Cursor,
    ] {
        let (folder, expected) = screens(harness);
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/screens")
            .join(folder);
        let recorded: BTreeSet<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        let judged: BTreeSet<_> = expected
            .iter()
            .map(|(name, _)| format!("{name}.json"))
            .collect();
        assert_eq!(recorded, judged, "{harness:?}");
        for (name, state) in expected {
            let reply = fs::read(folder.join(format!("{name}.json"))).unwrap();
            let reply: serde_json::Value = serde_json::from_slice(&reply).unwrap();
            let found = probe_composer(harness, reply["content"].as_str().unwrap());
            if found != state {
                wrong.push(format!("{harness:?} {name}: {found:?}, not {state:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn antigravity_1_6_5_truecolor_composer_keeps_work_separate_from_drafts() {
    let rule = "\x1b[38;2;60;64;67m────────────────────────────────\x1b[0m";
    for (above, input, column, footer, expected) in [
        ("", "", 3, "? for shortcuts", EMPTY),
        ("⣽ Generating...", "", 3, "esc to cancel", EMPTY),
        ("", "\x1b[1Chello", 8, "? for shortcuts", TYPED),
        ("⣽ Generating...", "\x1b[1Cx", 3, "esc to cancel", TYPED),
    ] {
        let screen = format!(
            "{above}\r\n{rule}\r\n\x1b[38;2;138;180;248m>\x1b[0m{input}\r\n{rule}\r\n\x1b[38;2;154;160;166m{footer}\x1b[3;{column}H"
        );
        assert_eq!(probe_composer(Harness::Antigravity, &screen), expected);
    }
}

/// Draws a draft the way the recorded screens show one: never dim, cursor on any of its cells.
fn draw_draft(harness: Harness, draft: &[String], row: usize, column: usize, band: bool) -> String {
    let paint = |line: usize, text: &str| -> String {
        text.chars()
            .chain([' '])
            .enumerate()
            .map(|(at, glyph)| {
                let under_cursor = harness != Harness::Codex && (line, at) == (row, column);
                if under_cursor {
                    format!("\u{1b}[7m{glyph}\u{1b}[27m")
                } else {
                    glyph.to_string()
                }
            })
            .collect()
    };
    let (edge, lead, more, first_column) = match harness {
        Harness::Claude => ("─".repeat(80), "❯ ", "  ", 2),
        Harness::Codex if band => (format!("\u{1b}[48;5;8m{}", " ".repeat(80)), "› ", "  ", 2),
        Harness::Codex => ("─".repeat(80), "› ", "  ", 2),
        Harness::Antigravity => ("─".repeat(80), "> ", "  ", 2),
        Harness::Cursor => (
            format!(" \u{1b}[48;5;8m{}\u{1b}[49m", " ".repeat(78)),
            " \u{1b}[48;5;8m → ",
            " \u{1b}[48;5;8m   ",
            4,
        ),
    };
    let mut rows = vec!["earlier answer".to_owned(), edge.clone()];
    for (line, text) in draft.iter().enumerate() {
        let lead = if line == 0 { lead } else { more };
        let end = if harness == Harness::Cursor {
            "\u{1b}[49m"
        } else {
            ""
        };
        rows.push(format!("{lead}{}{end}", paint(line, text)));
    }
    rows.push(edge);
    if band {
        rows.last_mut().unwrap().push_str("\u{1b}[49m");
    }
    if harness == Harness::Cursor {
        rows.push(String::new());
    }
    rows.push("  ~/work".into());
    let cursor = if harness == Harness::Cursor {
        (rows.len() + 1, 1)
    } else {
        (3 + row, first_column + column + 1)
    };
    format!("{}\u{1b}[{};{}H", rows.join("\r\n"), cursor.0, cursor.1)
}

/// Cursor wraps our line; only the blank at the end of a row may be missing.
#[hegel::test(test_cases = 200)]
fn our_line_is_ours_only_as_cursor_wraps_it(case: hegel::TestCase) {
    let kind = RexNudgeKind::ALL[case.draw(gs::integers::<usize>().max_value(2))];
    let words: Vec<&str> = kind.text().split(' ').collect();
    let mut rows = vec![String::new()];
    for word in &words {
        let row = rows.last_mut().unwrap();
        if row.is_empty() {
            row.push_str(word);
        } else if case.draw(gs::booleans()) {
            row.push(' ');
            row.push_str(word);
        } else {
            rows.push((*word).to_owned());
        }
    }
    let judge = |rows: &[String]| {
        let end = rows.last().unwrap().chars().count();
        let screen = draw_draft(Harness::Cursor, rows, rows.len() - 1, end, false);
        probe_composer(Harness::Cursor, &screen)
    };
    assert_eq!(judge(&rows), ComposerState::HoldsOurLine(kind), "{rows:?}");
    // One more blank between two characters is somebody else's.
    let row = case.draw(gs::integers::<usize>().max_value(rows.len() - 1));
    let at = case.draw(gs::integers::<usize>().max_value(rows[row].len() - 1));
    rows[row].insert(at, ' ');
    assert_eq!(judge(&rows), TYPED, "{rows:?}");
}

#[hegel::test(test_cases = 400)]
fn no_draft_is_ever_taken_for_an_empty_line(case: hegel::TestCase) {
    let harness = [
        Harness::Claude,
        Harness::Codex,
        Harness::Antigravity,
        Harness::Cursor,
    ][case.draw(gs::integers::<usize>().max_value(3))];
    let glyphs = ['x', ' ', '─', '❯', '→', '>', '@', ':', 'é', '界'];
    let lines = case.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let draft: Vec<String> = (0..lines)
        .map(|_| {
            let length = case.draw(gs::integers::<usize>().max_value(12));
            (0..length)
                .map(|_| glyphs[case.draw(gs::integers::<usize>().max_value(glyphs.len() - 1))])
                .collect()
        })
        .collect();
    let row = case.draw(gs::integers::<usize>().max_value(lines - 1));
    let column = case.draw(gs::integers::<usize>().max_value(draft[row].chars().count()));
    let band = harness == Harness::Codex && case.draw(gs::booleans());
    // A program that completes what is typed could show the rest dim behind it.
    let completed = !matches!(harness, Harness::Claude) && case.draw(gs::booleans());
    let mut screen = draw_draft(harness, &draft, row, column, band);
    if completed {
        screen = screen.replacen("\u{1b}[27m", "\u{1b}[27m\u{1b}[2mrest\u{1b}[22m", 1);
    }
    let found = probe_composer(harness, &screen);
    let nothing_typed = lines == 1 && draft[0].trim().is_empty();
    if nothing_typed && column == 0 {
        // Blanks after the cursor cannot be seen, and do no harm behind our line.
        assert!(matches!(found, EMPTY | OTHER), "{found:?}");
    } else {
        assert!(matches!(found, TYPED | OTHER), "{draft:?} {found:?}");
    }
}

fn load_screen(folder: &str, name: &str) -> String {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/screens")
        .join(folder)
        .join(format!("{name}.json"));
    let reply: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    reply["content"].as_str().unwrap().to_owned()
}

#[derive(Clone, Copy)]
enum RuleOccurrence {
    First,
    Last,
}

fn overlay_rule_text(rule_width: usize, offset: usize, overlay: &str) -> String {
    let overlay_len = overlay.chars().count();
    let trailing = rule_width
        .checked_sub(offset + overlay_len)
        .expect("overlay fits inside rule width");
    format!("{}{overlay}{}", "─".repeat(offset), "─".repeat(trailing))
}

fn overlay_recorded_rule(
    screen: &str,
    rule_width: usize,
    occurrence: RuleOccurrence,
    offset: usize,
    overlay: &str,
) -> String {
    let full_rule = "─".repeat(rule_width);
    let replacement = overlay_rule_text(rule_width, offset, overlay);
    let at = match occurrence {
        RuleOccurrence::First => screen
            .find(&full_rule)
            .expect("recorded screen contains first target rule"),
        RuleOccurrence::Last => screen
            .rfind(&full_rule)
            .expect("recorded screen contains last target rule"),
    };
    let mut out = String::with_capacity(screen.len() + replacement.len());
    out.push_str(screen.get(..at).unwrap());
    out.push_str(&replacement);
    out.push_str(screen.get(at + full_rule.len()..).unwrap());
    out
}

fn draw_ruled_screen(
    harness: Harness,
    top_rule: &str,
    lines: &[String],
    bottom_rule: &str,
    cursor_row_in_box: usize,
    cursor_col_in_line: usize,
) -> String {
    let lead = match harness {
        Harness::Claude => "❯ ",
        Harness::Codex => "› ",
        Harness::Antigravity => "> ",
        Harness::Cursor => panic!("ruled screens do not apply to Cursor"),
    };
    let mut rows = vec!["earlier answer".to_owned(), top_rule.to_owned()];
    for (index, line) in lines.iter().enumerate() {
        let prefix = if index == 0 { lead } else { "  " };
        rows.push(format!("{prefix}{line}"));
    }
    rows.push(bottom_rule.to_owned());
    rows.push("  ~/work".to_owned());
    format!(
        "{}\u{1b}[{};{}H",
        rows.join("\r\n"),
        3 + cursor_row_in_box,
        3 + cursor_col_in_line
    )
}

fn encode_base64(bytes: &[u8], url_safe: bool, padded: bool) -> String {
    let alphabet: &[u8; 64] = if url_safe {
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
    } else {
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
    };
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(alphabet[((triple >> 18) & 0x3f) as usize] as char);
        out.push(alphabet[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(alphabet[((triple >> 6) & 0x3f) as usize] as char);
        } else if padded {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(alphabet[(triple & 0x3f) as usize] as char);
        } else if padded {
            out.push('=');
        }
    }
    out
}

#[test]
fn idle_antigravity_with_live_osc52_tail_on_bottom_rule_is_empty() {
    const LIVE_TAIL: &str = "XhhbXBsZSB0YWlsZQ==";
    for (fixture, width) in [("empty", 80), ("wide", 190), ("narrow", 24)] {
        let screen = overlay_recorded_rule(
            &load_screen("antigravity", fixture),
            width,
            RuleOccurrence::Last,
            0,
            LIVE_TAIL,
        );
        assert_eq!(
            probe_composer(Harness::Antigravity, &screen),
            EMPTY,
            "antigravity/{fixture} ({width} cols) with live OSC 52 tail {LIVE_TAIL:?}"
        );
    }
}

#[test]
fn split_osc52_cut_points_and_positions_across_ruled_harnesses_are_empty() {
    let tails = [
        "]52;c;Y29uY2VwdHVhbA==",
        "52;c;Y29uY2VwdHVhbA==",
        ";c;Y29uY2VwdHVhbA==",
        "c;Y29uY2VwdHVhbA==",
        ";Y29uY2VwdHVhbA==",
        "Y29uY2VwdHVh=",
        "XhhbXBsZSB0YWlsZQ==",
        "Y29uY2VwdHVhbA",
        "Y29uY2VwdHVhbA==\\",
        "abc-DEF_012+345/678?",
    ];
    for (harness, folder) in [
        (Harness::Antigravity, "antigravity"),
        (Harness::Claude, "claude"),
        (Harness::Codex, "codex"),
    ] {
        let base = load_screen(folder, "empty");
        for tail in tails {
            let tail_len = tail.chars().count();
            for occurrence in [RuleOccurrence::Last, RuleOccurrence::First] {
                for offset in [0, 20, 80 - tail_len] {
                    let screen = overlay_recorded_rule(&base, 80, occurrence, offset, tail);
                    assert_eq!(
                        probe_composer(harness, &screen),
                        EMPTY,
                        "{harness:?} tail={tail:?} offset={offset}"
                    );
                }
            }
        }
    }

    // Wide Antigravity screen has 60-col history dividers above its 190-col composer box:
    // corrupting the 190-col top rule must still pair with the 190-col clean bottom rule.
    let wide = load_screen("antigravity", "wide");
    for offset in [0, 40, 190 - "XhhbXBsZSB0YWlsZQ==".len()] {
        let screen = overlay_recorded_rule(
            &wide,
            190,
            RuleOccurrence::First,
            offset,
            "XhhbXBsZSB0YWlsZQ==",
        );
        assert_eq!(
            probe_composer(Harness::Antigravity, &screen),
            EMPTY,
            "antigravity/wide top rule offset={offset}"
        );
    }

    // Claude renamed-chat screen: top rule is 68×─ + " fix-login ─" (80 cols), bottom is 80×─.
    let renamed = load_screen("claude", "renamed-chat");
    let renamed_top_corrupted = overlay_recorded_rule(
        &renamed,
        68,
        RuleOccurrence::First,
        0,
        "XhhbXBsZSB0YWlsZQ==",
    );
    assert_eq!(
        probe_composer(Harness::Claude, &renamed_top_corrupted),
        EMPTY,
        "claude/renamed-chat prefix overlay on top rule"
    );
    for offset in [0, 20, 80 - "XhhbXBsZSB0YWlsZQ==".len()] {
        let renamed_bottom_corrupted = overlay_recorded_rule(
            &renamed,
            80,
            RuleOccurrence::Last,
            offset,
            "XhhbXBsZSB0YWlsZQ==",
        );
        assert_eq!(
            probe_composer(Harness::Claude, &renamed_bottom_corrupted),
            EMPTY,
            "claude/renamed-chat bottom rule offset={offset}"
        );
    }

    // Exact MIN_INTACT_RULE (4) and SHORTEST_RULE (8) boundary: prefix, middle, and right-edge.
    let clean_8 = "─".repeat(8);
    for corrupted in ["abcd────", "────abcd", "──ab────", "────ab──"]
    {
        let screen = draw_ruled_screen(
            Harness::Antigravity,
            &clean_8,
            &[String::new()],
            corrupted,
            0,
            0,
        );
        assert_eq!(
            probe_composer(Harness::Antigravity, &screen),
            EMPTY,
            "8-col boundary {corrupted:?}"
        );
    }
}

#[test]
fn drafts_with_corrupted_bottom_rule_stay_non_empty() {
    const LIVE_TAIL: &str = "XhhbXBsZSB0YWlsZQ==";
    let draft_fixtures = [
        ("draft", 80),
        ("draft-cursor-at-start", 80),
        ("one-letter-cursor-at-start", 80),
        ("draft-of-two-lines", 80),
        ("narrow-draft", 24),
    ];
    for (harness, folder) in [
        (Harness::Antigravity, "antigravity"),
        (Harness::Claude, "claude"),
        (Harness::Codex, "codex"),
    ] {
        for (fixture, width) in draft_fixtures {
            let screen = overlay_recorded_rule(
                &load_screen(folder, fixture),
                width,
                RuleOccurrence::Last,
                0,
                LIVE_TAIL,
            );
            assert_eq!(
                probe_composer(harness, &screen),
                TYPED,
                "{harness:?}/{fixture} with bottom-rule OSC 52 overlay"
            );
        }
    }
}

#[test]
fn blank_first_line_with_osc52_like_continuation_line_is_never_empty() {
    let clean_80 = "─".repeat(80);
    let corrupted_80 = overlay_rule_text(80, 0, "Y29uY2VwdHVhbA==");
    let destroyed_80 = "A".repeat(80);
    // Line 2 gets a 2-space continuation prefix ("  "), making its exact trimmed width
    // 2 + 19 + 59 = 80 — identical to the clean top rule.
    let continuation = format!("XhhbXBsZSB0YWlsZQ=={}", "─".repeat(59));
    for harness in [Harness::Antigravity, Harness::Claude, Harness::Codex] {
        for (label, bottom_rule, expected) in [
            ("clean bottom rule", clean_80.as_str(), TYPED),
            ("corrupted bottom rule", corrupted_80.as_str(), TYPED),
            ("destroyed bottom rule", destroyed_80.as_str(), OTHER),
        ] {
            let screen = draw_ruled_screen(
                harness,
                &clean_80,
                &[String::new(), continuation.clone()],
                bottom_rule,
                0,
                0,
            );
            assert_eq!(
                probe_composer(harness, &screen),
                expected,
                "{harness:?} blank line 1 + continuation line 2 ({label})"
            );
        }
    }
}

#[test]
fn invalid_rule_overlays_and_broken_anchors_are_unrecognized() {
    let clean_80 = "─".repeat(80);
    let valid_80 = overlay_rule_text(80, 0, "XhhbXBsZSB0YWlsZQ==");
    let empty_row = [String::new()];
    let judge = |harness, top: &str, bottom: &str| {
        probe_composer(
            harness,
            &draw_ruled_screen(harness, top, &empty_row, bottom, 0, 0),
        )
    };

    // Non-OSC52 glyphs in prefix or middle overlays must fail closed.
    for bad in [
        "abc def",
        "@helper",
        "abcédef",
        "abc界def",
        "abc:def",
        "abc!def",
        "(abc)",
        "[abc]",
    ] {
        for offset in [0, 20] {
            let bottom = overlay_rule_text(80, offset, bad);
            assert_eq!(
                judge(Harness::Antigravity, &clean_80, &bottom),
                OTHER,
                "non-OSC52 overlay {bad:?} at offset {offset}"
            );
        }
    }

    // Dim rules, Claude @helper suffixes, wrong widths, < MIN_INTACT_RULE (4), < SHORTEST_RULE (8),
    // disjoint overlays, and double-corrupted rules must all fail closed.
    let dim_corrupted = format!("XhhbXBsZSB0YWlsZQ==\u{1b}[2m{}\u{1b}[22m", "─".repeat(61));
    let dim_trailing = format!("{}abc\u{1b}[2m─\u{1b}[22m", "─".repeat(76));
    let dim_split = "abc──\u{1b}[2m─\u{1b}[22m──".to_owned();
    let dim_top = format!("\u{1b}[2m{clean_80}\u{1b}[22m");
    let clean_helper_top = format!("{} @helper ─", "─".repeat(70));
    let overlaid_helper_top = format!("abc{} @helper ─", "─".repeat(67));
    let clean_24 = "─".repeat(24);
    let clean_8 = "─".repeat(8);
    let clean_7 = "─".repeat(7);
    let disjoint = format!(
        "{}abc{}def{}",
        "─".repeat(20),
        "─".repeat(20),
        "─".repeat(34)
    );
    let cases: &[(Harness, &str, String, &str)] = &[
        (
            Harness::Antigravity,
            &clean_80,
            dim_corrupted,
            "dim intact cells",
        ),
        (
            Harness::Antigravity,
            &clean_80,
            dim_trailing,
            "dim trailing ─",
        ),
        (
            Harness::Antigravity,
            &clean_8,
            dim_split,
            "dim ─ splitting intact run",
        ),
        (
            Harness::Antigravity,
            &dim_top,
            valid_80.clone(),
            "dim top anchor",
        ),
        (
            Harness::Claude,
            &clean_helper_top,
            clean_80.clone(),
            "clean @helper top",
        ),
        (
            Harness::Claude,
            &overlaid_helper_top,
            clean_80.clone(),
            "overlaid @helper top",
        ),
        (
            Harness::Antigravity,
            &clean_80,
            overlay_rule_text(79, 0, "XhhbXBsZSB0YWlsZQ=="),
            "width 79",
        ),
        (
            Harness::Antigravity,
            &clean_80,
            overlay_rule_text(81, 0, "XhhbXBsZSB0YWlsZQ=="),
            "width 81",
        ),
        (
            Harness::Antigravity,
            &clean_7,
            "abc────".to_owned(),
            "width 7 < SHORTEST_RULE",
        ),
        (
            Harness::Antigravity,
            &clean_80,
            format!("{}───", "A".repeat(77)),
            "80-col 3 intact",
        ),
        (
            Harness::Antigravity,
            &clean_80,
            "A".repeat(80),
            "80-col 0 intact",
        ),
        (
            Harness::Antigravity,
            &clean_24,
            format!("{}───", "A".repeat(21)),
            "24-col 3 intact",
        ),
        (
            Harness::Antigravity,
            &clean_8,
            "AAAAA───".to_owned(),
            "8-col prefix 3 intact",
        ),
        (
            Harness::Antigravity,
            &clean_8,
            "───AA───".to_owned(),
            "8-col middle 3+3 intact",
        ),
        (
            Harness::Antigravity,
            &clean_8,
            "───AAAAA".to_owned(),
            "8-col right-edge 3 intact",
        ),
        (
            Harness::Antigravity,
            &clean_80,
            disjoint,
            "disjoint double overlay",
        ),
        (
            Harness::Antigravity,
            &valid_80,
            valid_80.clone(),
            "both rules corrupted",
        ),
    ];
    for (harness, top, bottom, label) in cases {
        assert_eq!(judge(*harness, top, bottom), OTHER, "{label}");
    }

    // Dim styling on the overlay text itself does not invalidate intact non-dim ─ cells.
    let dim_overlay_text = format!("\u{1b}[2mabc\u{1b}[22m{}", "─".repeat(77));
    assert_eq!(
        judge(Harness::Antigravity, &clean_80, &dim_overlay_text),
        EMPTY
    );

    // Boundary cursor positions (row 0, last row, past last row) fail closed without panicking.
    for cursor_row in [1, 5, 6] {
        let screen = format!("{clean_80}\r\n> \r\n{valid_80}\r\n  ~/work\u{1b}[{cursor_row};3H");
        assert_eq!(probe_composer(Harness::Antigravity, &screen), OTHER);
    }
}

#[test]
fn non_composer_screens_with_corrupted_rule_stay_unrecognized() {
    const LIVE_TAIL: &str = "XhhbXBsZSB0YWlsZQ==";
    // Two-rule screens: corrupting one 80-col rule leaves the sibling 80-col rule intact as an
    // anchor (or dim on claude/list-of-sessions), plus single 80-col rule screens below.
    let cases = [
        (
            Harness::Antigravity,
            "antigravity",
            "shell-mode",
            RuleOccurrence::Last,
        ),
        (
            Harness::Antigravity,
            "antigravity",
            "help",
            RuleOccurrence::Last,
        ),
        (
            Harness::Antigravity,
            "antigravity",
            "artifacts-panel",
            RuleOccurrence::Last,
        ),
        (
            Harness::Antigravity,
            "antigravity",
            "model-picker",
            RuleOccurrence::Last,
        ),
        (
            Harness::Claude,
            "claude",
            "shell-mode",
            RuleOccurrence::Last,
        ),
        (
            Harness::Claude,
            "claude",
            "permission",
            RuleOccurrence::First,
        ),
        (
            Harness::Claude,
            "claude",
            "list-of-sessions",
            RuleOccurrence::Last,
        ),
        (Harness::Codex, "codex", "shell-mode", RuleOccurrence::Last),
        (
            Harness::Codex,
            "codex",
            "history-search",
            RuleOccurrence::Last,
        ),
        (
            Harness::Antigravity,
            "antigravity",
            "permission",
            RuleOccurrence::Last,
        ),
        (
            Harness::Antigravity,
            "antigravity",
            "question",
            RuleOccurrence::Last,
        ),
        (
            Harness::Claude,
            "claude",
            "history-search",
            RuleOccurrence::Last,
        ),
        (Harness::Claude, "claude", "question", RuleOccurrence::Last),
    ];
    for (harness, folder, fixture, occurrence) in cases {
        let screen =
            overlay_recorded_rule(&load_screen(folder, fixture), 80, occurrence, 0, LIVE_TAIL);
        assert_eq!(
            probe_composer(harness, &screen),
            OTHER,
            "{folder}/{fixture}"
        );
    }
}

#[test]
fn claude_renamed_chat_with_wide_chars_uses_unequal_width_clean_fallback() {
    // Two CJK wide chars take 4 terminal columns but 2 Cells in StyledScreen, so an 80-column
    // renamed-chat rule counts as 78 cells while its plain sibling counts as 80 cells.
    let top_80 = "─".repeat(80);
    let bottom_78 = format!("{} 会話 ─", "─".repeat(73));
    let empty_screen =
        draw_ruled_screen(Harness::Claude, &top_80, &[String::new()], &bottom_78, 0, 0);
    assert_eq!(probe_composer(Harness::Claude, &empty_screen), EMPTY);

    let draft_screen = draw_ruled_screen(
        Harness::Claude,
        &top_80,
        &["hello".to_owned()],
        &bottom_78,
        0,
        5,
    );
    assert_eq!(probe_composer(Harness::Claude, &draft_screen), TYPED);
}

#[hegel::test(test_cases = 200)]
fn split_osc52_rule_overlay_preserves_composer_classification(case: hegel::TestCase) {
    let harness = [Harness::Antigravity, Harness::Claude, Harness::Codex]
        [case.draw(gs::integers::<usize>().max_value(2))];
    let width = case.draw(gs::integers::<usize>().min_value(8).max_value(190));
    let corrupt_top = case.draw(gs::booleans());
    let position = case.draw(gs::integers::<usize>().max_value(2));

    // Build an arbitrary OSC 52 sequence payload (standard or URL-safe base64, padded or unpadded,
    // or clipboard query '?') and slice from a random cut point to model any split OSC 52 tail.
    let selection = ["c", "p", ""][case.draw(gs::integers::<usize>().max_value(2))];
    let raw_len = case.draw(gs::integers::<usize>().min_value(1).max_value(96));
    let raw_bytes: Vec<u8> = (0..raw_len)
        .map(|_| case.draw(gs::integers::<u8>()))
        .collect();
    let query = case.draw(gs::booleans()) && raw_len <= 2;
    let payload = if query {
        "?".to_owned()
    } else {
        encode_base64(
            &raw_bytes,
            case.draw(gs::booleans()),
            case.draw(gs::booleans()),
        )
    };
    let st_tail = if case.draw(gs::booleans()) { "\\" } else { "" };
    let full_osc52 = format!("]52;{selection};{payload}{st_tail}");
    let cut = case.draw(gs::integers::<usize>().max_value(full_osc52.len() - 1));
    let mut tail = full_osc52.get(cut..).unwrap().to_owned();
    // Ensure the drawn tail can reach any overlay length up to `width`, including < 4 intact cells.
    while tail.len() < width {
        tail.push_str(&encode_base64(&raw_bytes, false, false));
    }

    // Draw overlay_len across both valid (>= 4 intact) and rule-destroying (< 4 intact) cases.
    let (offset, overlay_len, max_intact) = match position {
        // Prefix at col 0: overlay_len in 1..=width, intact = width - overlay_len.
        0 => {
            let len = if case.draw(gs::booleans()) {
                // Deliberately exercise the boundary band around MIN_INTACT_RULE (0..=5 intact).
                case.draw(
                    gs::integers::<usize>()
                        .min_value(width.saturating_sub(5).max(1))
                        .max_value(width),
                )
            } else {
                case.draw(gs::integers::<usize>().min_value(1).max_value(width))
            };
            (0, len, width - len)
        }
        // Middle: leading >= 1, trailing >= 1, max_intact = max(leading, trailing).
        1 => {
            let offset = case.draw(gs::integers::<usize>().min_value(1).max_value(width - 2));
            let max_len = width - offset - 1;
            let len = case.draw(gs::integers::<usize>().min_value(1).max_value(max_len));
            let trailing = width - offset - len;
            (offset, len, offset.max(trailing))
        }
        // Right-edge suffix: leading >= 1, trailing = 0, max_intact = leading.
        _ => {
            let len = if case.draw(gs::booleans()) {
                case.draw(
                    gs::integers::<usize>()
                        .min_value(width.saturating_sub(5).max(1))
                        .max_value(width - 1),
                )
            } else {
                case.draw(gs::integers::<usize>().min_value(1).max_value(width - 1))
            };
            let leading = width - len;
            (leading, len, leading)
        }
    };

    let overlay = tail.get(..overlay_len).unwrap();
    let clean_rule = "─".repeat(width);
    let corrupted_rule = overlay_rule_text(width, offset, overlay);
    let (top_rule, bottom_rule) = if corrupt_top {
        (corrupted_rule.as_str(), clean_rule.as_str())
    } else {
        (clean_rule.as_str(), corrupted_rule.as_str())
    };

    let has_draft = case.draw(gs::booleans());
    let (lines, cursor_row, cursor_col) = if has_draft {
        let draft_glyphs = ['x', 'a', '─', ' ', '@', ':', 'é'];
        let line_count = case.draw(gs::integers::<usize>().min_value(1).max_value(3));
        let mut lines: Vec<String> = (0..line_count)
            .map(|_| {
                let n = case.draw(gs::integers::<usize>().max_value(10));
                (0..n)
                    .map(|_| {
                        draft_glyphs
                            [case.draw(gs::integers::<usize>().max_value(draft_glyphs.len() - 1))]
                    })
                    .collect()
            })
            .collect();
        if line_count == 1 && lines[0].trim().is_empty() {
            lines[0].push('x');
        }
        let row = case.draw(gs::integers::<usize>().max_value(line_count - 1));
        let col = case.draw(gs::integers::<usize>().max_value(lines[row].chars().count()));
        (lines, row, col)
    } else {
        (vec![String::new()], 0, 0)
    };

    let screen = draw_ruled_screen(
        harness,
        top_rule,
        &lines,
        bottom_rule,
        cursor_row,
        cursor_col,
    );
    let expected = if max_intact < 4 {
        OTHER
    } else if has_draft {
        TYPED
    } else {
        EMPTY
    };
    assert_eq!(
        probe_composer(harness, &screen),
        expected,
        "harness={harness:?} width={width} corrupt_top={corrupt_top} offset={offset} len={overlay_len} max_intact={max_intact} has_draft={has_draft} overlay={overlay:?}"
    );
}
