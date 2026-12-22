//! Only a complete, bottom-anchored input region can qualify. Never retain the screen.
use crate::domain::{ComposerState, RexInteractiveHarness};

pub(crate) fn probe_composer(harness: RexInteractiveHarness, screen: &str) -> ComposerState {
    let mut lines = screen.trim_end_matches(['\n', '\r']).lines().rev();
    let (Some(bottom), Some(input), Some(top)) = (lines.next(), lines.next(), lines.next()) else {
        return ComposerState::Unrecognized;
    };
    let (left, right, prompt) = match harness {
        RexInteractiveHarness::Antigravity => ("╭", "╰", "│ > "),
        RexInteractiveHarness::Cursor => ("╭", "╰", "│ → "),
        RexInteractiveHarness::Claude => ("", "", "❯"),
        RexInteractiveHarness::Codex => ("", "", "›"),
    };
    let border = |line: &str, start: &str, end: &str| {
        line.strip_prefix(start)
            .and_then(|s| s.strip_suffix(end))
            .is_some_and(|s| s.chars().count() >= 8 && s.chars().all(|c| c == '─'))
    };
    let boxed = !left.is_empty();
    if !border(top, left, if boxed { "╮" } else { "" })
        || !border(bottom, right, if boxed { "╯" } else { "" })
        || top.chars().count() != bottom.chars().count()
    {
        return ComposerState::Unrecognized;
    }
    let Some(body) = input.strip_prefix(prompt).and_then(|s| {
        if boxed {
            s.strip_suffix('│')
        } else {
            Some(s)
        }
    }) else {
        return ComposerState::Unrecognized;
    };
    if body.bytes().all(|b| b == b' ') {
        ComposerState::Empty
    } else {
        ComposerState::NonEmpty
    }
}

#[cfg(test)]
#[path = "composer_probe_test.rs"]
mod tests;
