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
