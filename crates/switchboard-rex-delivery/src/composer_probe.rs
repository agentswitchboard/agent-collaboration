//! Is the program's input line surely empty? Asked of the styled screen, never of its text alone:
//! a suggestion and a draft can read the same, but only a suggestion is dim. Anything that does
//! not match a recorded shape is not empty. Never retain the screen.
use crate::{
    domain::{ComposerState, RexInteractiveHarness, RexNudgeKind},
    styled_screen::{Cell, Colour, Position, StyledScreen},
};

const RULE: char = '─';
const SHORTEST_RULE: usize = 8;
/// Prompt character and the blank after it.
const PROMPT_WIDTH: usize = 2;
/// Claude shows this hint when the line speaks to one of its helpers instead of the chat.
const CLAUDE_HELPER_HINT: &str = "Message @";
/// Cursor shows this in its input line for as long as it works. It reports no status to Rex.
const CURSOR_WORKING_HINT: &str = "ctrl+c";
/// Cursor prints its mode, model and folder below the input line, wrapped in a narrow pane.
const CURSOR_LONGEST_FOOTER: usize = 5;

pub(crate) fn probe_composer(harness: RexInteractiveHarness, screen: &str) -> ComposerState {
    let Some(screen) = StyledScreen::parse(screen) else {
        return ComposerState::Unrecognized;
    };
    match harness {
        RexInteractiveHarness::Claude => probe_at_cursor(&screen, '❯'),
        RexInteractiveHarness::Codex => probe_at_cursor(&screen, '›'),
        RexInteractiveHarness::Antigravity => probe_at_cursor(&screen, '>'),
        RexInteractiveHarness::Cursor => probe_painted_line(&screen),
    }
    .unwrap_or(ComposerState::Unrecognized)
}

/// Claude, Codex and Antigravity keep the terminal's cursor where the next key lands. A menu or a
/// search that takes the keys therefore moves it away, even when the input line stays on screen.
fn probe_at_cursor(screen: &StyledScreen, prompt: char) -> Option<ComposerState> {
    let input = ruled_input(screen).or_else(|| coloured_input(screen, 0))?;
    let (first, more) = input.split_first()?;
    let (lead, typed) = first.cells.split_at_checked(1)?;
    if lead.first()?.glyph != prompt || typed.first().is_some_and(|cell| !cell.is_blank()) {
        return None;
    }
    let home = Position {
        row: first.row,
        column: PROMPT_WIDTH,
    };
    if screen.cursor != home {
        return Some(ComposerState::NonEmpty);
    }
    Some(match read_line(typed.get(1..).unwrap_or_default(), more) {
        InputText::Blank => ComposerState::Empty,
        InputText::Suggestion(hint) if hint.starts_with(CLAUDE_HELPER_HINT) => {
            ComposerState::Unrecognized
        }
        InputText::Suggestion(_) => ComposerState::Empty,
        InputText::Draft(_) => ComposerState::NonEmpty,
    })
}

/// Cursor hides the terminal's cursor below its output and paints one of its own, so the input
/// line is found by its coloured band. Cursor always shows a hint in an empty line, and its
/// pickers open below the band while the empty line stays: only the plain footer may follow.
fn probe_painted_line(screen: &StyledScreen) -> Option<ComposerState> {
    let prompt = screen.rows.iter().rposition(|row| {
        matches!(row.get(..4), Some([edge, pad, arrow, gap])
            if edge.is_blank() && edge.background.is_none()
                && pad.is_blank() && pad.background.is_some()
                && arrow.glyph == '→' && arrow.background == pad.background
                && gap.is_blank())
    })?;
    let band = coloured_band(screen, prompt, 1)?;
    if band.start + 1 != prompt || !footer_follows(screen, band.end) {
        return None;
    }
    let arrow = screen.rows.get(prompt)?.get(2)?;
    let first = screen.rows.get(prompt)?.get(4..).unwrap_or_default();
    let more: Vec<_> = (prompt + 1..band.end - 1)
        .filter_map(|row| input_row(screen, row))
        .collect();
    Some(match (arrow.dim, read_line(first, &more)) {
        (true, InputText::Suggestion(hint)) if hint.contains(CURSOR_WORKING_HINT) => {
            ComposerState::ProgramWorking
        }
        (true, InputText::Suggestion(_)) => ComposerState::Empty,
        (false, InputText::Draft(draft)) => RexNudgeKind::ALL
            .into_iter()
            .find(|kind| without_blanks(kind.text()) == without_blanks(&draft))
            .map_or(ComposerState::NonEmpty, ComposerState::HoldsOurLine),
        (true, InputText::Draft(_)) => ComposerState::NonEmpty,
        (true, InputText::Blank) | (false, InputText::Blank | InputText::Suggestion(_)) => {
            ComposerState::Unrecognized
        }
    })
}

struct InputRow<'a> {
    row: usize,
    cells: &'a [Cell],
}
fn input_row(screen: &StyledScreen, row: usize) -> Option<InputRow<'_>> {
    Some(InputRow {
        row,
        cells: screen.rows.get(row)?,
    })
}

/// The rows between the rule above the cursor and the rule below it.
fn ruled_input(screen: &StyledScreen) -> Option<Vec<InputRow<'_>>> {
    let cursor = screen.cursor.row;
    let top = screen
        .rows
        .get(..cursor)?
        .iter()
        .rposition(|row| is_rule(row))?;
    let below = screen
        .rows
        .get(cursor + 1..)?
        .iter()
        .position(|row| is_rule(row))?;
    (top + 1..cursor + 1 + below)
        .map(|row| input_row(screen, row))
        .collect()
}

/// A full-width line, which Claude may end with the chat's name. Claude's list of all sessions
/// has a line for starting a new one between dim rules, so a dim rule is none.
fn is_rule(row: &[Cell]) -> bool {
    let drawn = row
        .iter()
        .take_while(|cell| cell.glyph == RULE && !cell.dim)
        .count();
    let name: String = row.iter().skip(drawn).map(|cell| cell.glyph).collect();
    let name = name.trim_end();
    drawn >= SHORTEST_RULE
        && (name.is_empty()
            || name
                .strip_suffix(RULE)
                .map(|name| name.trim_end_matches(RULE))
                .and_then(|name| name.strip_prefix(' ')?.strip_suffix(' '))
                .is_some_and(|name| !name.trim().is_empty() && !name.starts_with('@')))
}

/// Codex draws a coloured band instead of rules when the terminal tells it its colours, as the
/// Rex app does.
fn coloured_input(screen: &StyledScreen, column: usize) -> Option<Vec<InputRow<'_>>> {
    let band = coloured_band(screen, screen.cursor.row, column)?;
    (band.start + 1..band.end - 1)
        .map(|row| input_row(screen, row))
        .collect()
}

/// All neighbouring rows with one background, of which the first and the last are blank.
fn coloured_band(
    screen: &StyledScreen,
    inside: usize,
    column: usize,
) -> Option<std::ops::Range<usize>> {
    let background_of =
        |row: usize| -> Option<Colour> { screen.rows.get(row)?.get(column)?.background };
    let background = background_of(inside)?;
    let start = (0..inside)
        .rev()
        .take_while(|row| background_of(*row) == Some(background))
        .last()?;
    let last = (inside + 1..screen.rows.len())
        .take_while(|row| background_of(*row) == Some(background))
        .last()?;
    let blank = |row: usize| {
        screen
            .rows
            .get(row)
            .is_some_and(|cells| cells.iter().all(|cell| cell.is_blank()))
    };
    (blank(start) && blank(last)).then_some(start..last + 1)
}

/// One blank row, then the footer, which ends with the folder; nothing after it but the cursor.
fn footer_follows(screen: &StyledScreen, below_band: usize) -> bool {
    let Some([gap, footer @ ..]) = screen.rows.get(below_band..) else {
        return false;
    };
    let text = |row: &Vec<Cell>| row.iter().map(|cell| cell.glyph).collect::<String>();
    text(gap).trim().is_empty()
        && (1..=CURSOR_LONGEST_FOOTER).contains(&footer.len())
        && footer.iter().all(|row| !text(row).trim().is_empty())
        && footer
            .last()
            .is_some_and(|row| text(row).trim_start().starts_with(['~', '/']))
        && screen.cursor
            == Position {
                row: screen.rows.len(),
                column: 0,
            }
}

enum InputText {
    Blank,
    Suggestion(String),
    Draft(String),
}

/// Text counts as a suggestion only when all of it is dim. The cursor's own cell is painted
/// inverse and loses its dimness; it is excused only where dim text goes on after it.
fn read_line(first: &[Cell], more: &[InputRow<'_>]) -> InputText {
    let written = |cell: &&Cell| !cell.is_blank();
    let is_dim_text = |cell: &Cell| !cell.is_blank() && cell.dim;
    let text: String = first
        .iter()
        .map(|cell| cell.glyph)
        .chain(
            more.iter()
                .flat_map(|row| std::iter::once(' ').chain(row.cells.iter().map(|c| c.glyph))),
        )
        .collect();
    let text = text.trim().to_owned();
    let under_cursor = first
        .first()
        .is_some_and(|cell| cell.inverse && !cell.dim && !cell.is_blank());
    let after_cursor = first.get(usize::from(under_cursor)..).unwrap_or_default();
    let every_row_continues = more.iter().all(|row| row.cells.iter().any(is_dim_text));
    let all_dim = after_cursor
        .iter()
        .chain(more.iter().flat_map(|row| row.cells))
        .filter(written)
        .all(|cell| cell.dim);
    if text.is_empty() && more.is_empty() {
        InputText::Blank
    } else if all_dim && every_row_continues && after_cursor.iter().any(is_dim_text) {
        InputText::Suggestion(text)
    } else {
        InputText::Draft(text)
    }
}

/// A narrow pane breaks a line anywhere, so only the written characters are compared.
fn without_blanks(text: &str) -> String {
    text.split_whitespace().collect()
}

#[cfg(test)]
#[path = "composer_probe_test.rs"]
mod tests;
