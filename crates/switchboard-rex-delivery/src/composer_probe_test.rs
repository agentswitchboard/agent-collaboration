use super::{ComposerState, RexInteractiveHarness as Harness, probe_composer};
#[test]
fn transcript_changes_are_ignored_but_drafts_and_obscured_prompts_are_not() {
    for (harness, top, prompt, bottom) in [
        (Harness::Codex, "────────", "›", "────────"),
        (Harness::Claude, "────────", "❯", "────────"),
        (
            Harness::Antigravity,
            "╭────────╮",
            "│ >      │",
            "╰────────╯",
        ),
        (Harness::Cursor, "╭────────╮", "│ →      │", "╰────────╯"),
    ] {
        for transcript in ["thinking", "other text"] {
            let screen = format!("{transcript}\n{top}\n{prompt}\n{bottom}");
            assert_eq!(probe_composer(harness, &screen), ComposerState::Empty);
            assert_eq!(
                probe_composer(harness, &format!("{screen}\npicker")),
                ComposerState::Unrecognized
            );
        }
        let draft = if prompt.ends_with('│') {
            prompt.replace("   │", "x  │")
        } else {
            format!("{prompt} x")
        };
        assert_eq!(
            probe_composer(harness, &format!("{top}\n{draft}\n{bottom}")),
            ComposerState::NonEmpty
        );
        assert_eq!(
            probe_composer(harness, "modal"),
            ComposerState::Unrecognized
        );
    }
}
