//! Is the program's input line surely empty? Asked of the styled screen, never of its text alone:
//! a suggestion and a draft can read the same, but only a suggestion is dim. Anything that does
//! not match a recorded shape (or a ruled composer whose single overlaid rule matches its clean
//! sibling's width with a strict OSC 52 tail and enough intact rule cells) is not empty. Never
//! retain the screen.
use crate::{
    domain::{ComposerState, RexInteractiveHarness, RexNudgeKind},
    styled_screen::{Cell, Colour, Position, StyledScreen},
};

const CLAUDE_PROMPT: char = '❯';
const RULE: char = '─';
const SHORTEST_RULE: usize = 8;
const MIN_INTACT_RULE: usize = 4;
/// Prompt character and the blank after it.
const PROMPT_WIDTH: usize = 2;
/// Claude shows this hint when the line speaks to one of its helpers instead of the chat.
const CLAUDE_HELPER_HINT: &str = "Message @";
/// Cursor reports no status to Rex. While it works it shows this in its empty input line, and
/// above the line a turning sign of two braille characters, also when something is typed.
const CURSOR_WORKING_HINT: &str = "ctrl+c";
const BRAILLE: std::ops::RangeInclusive<char> = '\u{2800}'..='\u{28ff}';
/// After Cursor's edge, pad, arrow and gap.
const CURSOR_TEXT_COLUMN: usize = 4;
/// Cursor prints its mode, model and folder below the input line, wrapped in a narrow pane.
const CURSOR_LONGEST_FOOTER: usize = 5;

pub(crate) fn probe_composer(harness: RexInteractiveHarness, screen: &str) -> ComposerState {
    let Some(screen) = StyledScreen::parse(screen) else {
        return ComposerState::Unrecognized;
    };
    match harness {
        RexInteractiveHarness::Claude => probe_at_cursor(&screen, CLAUDE_PROMPT),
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
    // Only Claude paints the cursor over the first letter of a suggestion.
    let paints_cursor = prompt == CLAUDE_PROMPT;
    let first = typed.get(1..).unwrap_or_default();
    Some(match read_line(first, more, paints_cursor) {
        InputText::Blank => ComposerState::Empty,
        InputText::Suggestion(hint) if hint.starts_with(CLAUDE_HELPER_HINT) => {
            ComposerState::Unrecognized
        }
        InputText::Suggestion(_) => ComposerState::Empty,
        InputText::Draft => ComposerState::NonEmpty,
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
    if turns_above(screen, band.start) {
        return Some(ComposerState::ProgramWorking);
    }
    if band.start + 1 != prompt || !footer_follows(screen, band.end) {
        return None;
    }
    // The arrow is dim only while nothing is typed.
    let arrow = screen.rows.get(prompt)?.get(2)?;
    let first = screen
        .rows
        .get(prompt)?
        .get(CURSOR_TEXT_COLUMN..)
        .unwrap_or_default();
    let more: Vec<_> = (prompt + 1..band.end - 1)
        .filter_map(|row| input_row(screen, row))
        .collect();
    Some(match (arrow.dim, read_line(first, &more, true)) {
        (true, InputText::Suggestion(hint)) if hint.contains(CURSOR_WORKING_HINT) => {
            ComposerState::ProgramWorking
        }
        (true, InputText::Suggestion(_)) => ComposerState::Empty,
        (false, InputText::Draft) => {
            let more = more
                .iter()
                .map(|row| row.cells.get(CURSOR_TEXT_COLUMN..).unwrap_or_default());
            let rows: Vec<String> = std::iter::once(first).chain(more).map(text_of).collect();
            RexNudgeKind::ALL
                .into_iter()
                .find(|kind| is_wrapped(kind.text(), &rows))
                .map_or(ComposerState::NonEmpty, ComposerState::HoldsOurLine)
        }
        (true, InputText::Draft) => ComposerState::NonEmpty,
        (true, InputText::Blank) | (false, InputText::Blank | InputText::Suggestion(_)) => {
            ComposerState::Unrecognized
        }
    })
}

/// The sign's two characters stand side by side, or one below the other in a narrow pane.
fn turns_above(screen: &StyledScreen, band: usize) -> bool {
    let turns = |row: usize, column: usize| {
        let cell = screen.rows.get(row).and_then(|row| row.get(column));
        cell.is_some_and(|cell| BRAILLE.contains(&cell.glyph))
    };
    (0..band).any(|row| turns(row, 1) && (turns(row, 2) || (row + 1 < band && turns(row + 1, 1))))
}

/// Whether the rows hold `line` and nothing else. A row ends inside a word or between two words;
/// only the one blank between them may be missing there.
fn is_wrapped(line: &str, rows: &[String]) -> bool {
    let mut rest = line;
    for row in rows {
        let Some(after) = rest.strip_prefix(row.as_str()).filter(|_| !row.is_empty()) else {
            return false;
        };
        rest = after.strip_prefix(' ').unwrap_or(after);
    }
    rest.is_empty()
}

fn text_of(cells: &[Cell]) -> String {
    let text: String = cells.iter().map(|cell| cell.glyph).collect();
    text.trim_end().to_owned()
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
    let (top, below) = composer_rule_bounds(screen)?;
    (top + 1..below).map(|row| input_row(screen, row)).collect()
}

fn trimmed_width(row: &[Cell]) -> usize {
    row.iter()
        .rposition(|cell| !cell.is_blank())
        .map_or(0, |last| last + 1)
}

fn is_rule_cell(cell: &Cell) -> bool {
    cell.glyph == RULE && !cell.dim
}

fn is_claude_chat_name_suffix(cells: &[Cell]) -> bool {
    let trailing = cells
        .iter()
        .rev()
        .take_while(|cell| is_rule_cell(cell))
        .count();
    if trailing == 0 {
        return false;
    }
    let Some(middle) = cells
        .len()
        .checked_sub(trailing)
        .and_then(|end| cells.get(..end))
    else {
        return false;
    };
    let name: String = middle.iter().map(|cell| cell.glyph).collect();
    name.strip_prefix(' ')
        .and_then(|name| name.strip_suffix(' '))
        .is_some_and(|name| !name.trim().is_empty() && !name.starts_with('@'))
}

/// A full-width line, which Claude may end with the chat's name. Claude's list of all sessions
/// has a line for starting a new one between dim rules, so a dim rule is none.
fn clean_rule_width(row: &[Cell]) -> Option<usize> {
    let width = trimmed_width(row);
    let cells = row.get(..width)?;
    let drawn = cells.iter().take_while(|cell| is_rule_cell(cell)).count();
    if drawn < SHORTEST_RULE {
        return None;
    }
    let rest = cells.get(drawn..).unwrap_or_default();
    (rest.is_empty() || is_claude_chat_name_suffix(rest)).then_some(width)
}

fn is_osc52_tail_char(glyph: char) -> bool {
    glyph.is_ascii_alphanumeric()
        || matches!(glyph, '+' | '/' | '=' | ';' | ']' | '\\' | '-' | '_' | '?')
}

/// One horizontal rule partially overwritten in place by a split OSC 52 clipboard tail, paired
/// against a clean sibling rule of the same trimmed width.
fn is_osc52_corrupted_rule(row: &[Cell], expected_width: usize) -> bool {
    let width = trimmed_width(row);
    if width != expected_width || width < SHORTEST_RULE {
        return false;
    }
    let Some(cells) = row.get(..width) else {
        return false;
    };
    // Shape A: prefix overlay at column 0, including optional Claude renamed-chat suffix.
    let overlay_len = cells
        .iter()
        .take_while(|cell| is_osc52_tail_char(cell.glyph))
        .count();
    if overlay_len > 0 {
        let rest = cells.get(overlay_len..).unwrap_or_default();
        let intact = rest.iter().take_while(|cell| is_rule_cell(cell)).count();
        let tail = rest.get(intact..).unwrap_or_default();
        if intact >= MIN_INTACT_RULE && (tail.is_empty() || is_claude_chat_name_suffix(tail)) {
            return true;
        }
    }
    // Shape B: single contiguous middle or right-edge overlay after leading non-dim ─.
    let leading = cells.iter().take_while(|cell| is_rule_cell(cell)).count();
    let after_leading = cells.get(leading..).unwrap_or_default();
    let trailing = after_leading
        .iter()
        .rev()
        .take_while(|cell| is_rule_cell(cell))
        .count();
    let Some(overlay_end) = after_leading.len().checked_sub(trailing) else {
        return false;
    };
    let overlay = after_leading.get(..overlay_end).unwrap_or_default();
    leading > 0
        && !overlay.is_empty()
        && leading.max(trailing) >= MIN_INTACT_RULE
        && overlay.iter().all(|cell| is_osc52_tail_char(cell.glyph))
}

fn composer_rule_bounds(screen: &StyledScreen) -> Option<(usize, usize)> {
    let cursor = screen.cursor.row;
    let below_start = cursor.checked_add(1)?;
    let above = screen.rows.get(..cursor)?;
    let below_rows = screen.rows.get(below_start..)?;
    let top_clean = above
        .iter()
        .enumerate()
        .rev()
        .find_map(|(row, cells)| clean_rule_width(cells).map(|width| (row, width)));
    let below_clean = below_rows.iter().enumerate().find_map(|(offset, cells)| {
        clean_rule_width(cells).map(|width| (below_start + offset, width))
    });
    if let (Some((top, top_width)), Some((below, below_width))) = (top_clean, below_clean)
        && top_width == below_width
    {
        return Some((top, below));
    }
    if let Some((top, width)) = top_clean
        && let Some(offset) = below_rows
            .iter()
            .position(|cells| is_osc52_corrupted_rule(cells, width))
    {
        return Some((top, below_start + offset));
    }
    if let Some((below, width)) = below_clean
        && let Some(top) = above
            .iter()
            .rposition(|cells| is_osc52_corrupted_rule(cells, width))
        && top_clean.is_none_or(|(clean_top, _)| top > clean_top)
    {
        return Some((top, below));
    }
    match (top_clean, below_clean) {
        (Some((top, _)), Some((below, _))) => Some((top, below)),
        _ => None,
    }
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
    Draft,
}

/// Text counts as a suggestion only when all of it is dim. A program that paints its own cursor
/// draws the letter below it inverse and no longer dim; that letter is excused only where dim text
/// goes on after it.
fn read_line(first: &[Cell], more: &[InputRow<'_>], paints_cursor: bool) -> InputText {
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
    let under_cursor = paints_cursor
        && first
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
        InputText::Draft
    }
}

#[cfg(test)]
#[path = "composer_probe_test.rs"]
mod tests;
