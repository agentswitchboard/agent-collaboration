//! Rex's styled copy of the live screen, read into cells. Only escapes seen in real copies are
//! understood; anything else yields no screen, and a caller without a screen sends nothing.

/// The most bytes Rex returns in one reply. A longer screen arrives cut and is not read.
pub(crate) const MAX_SCREEN_BYTES: u32 = 983_040;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Colour {
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Style {
    dim: bool,
    inverse: bool,
    background: Option<Colour>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cell {
    pub(crate) glyph: char,
    pub(crate) dim: bool,
    pub(crate) inverse: bool,
    pub(crate) background: Option<Colour>,
}
impl Cell {
    pub(crate) fn is_blank(self) -> bool {
        self.glyph.is_whitespace()
    }
}

/// Zero-based, counted from the top left of the live screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Position {
    pub(crate) row: usize,
    pub(crate) column: usize,
}

#[derive(Debug)]
pub(crate) struct StyledScreen {
    pub(crate) rows: Vec<Vec<Cell>>,
    pub(crate) cursor: Position,
}

impl StyledScreen {
    /// Reads a `vt` reply requested with `extra_cursor`, whose last move names the cursor cell.
    pub(crate) fn parse(content: &str) -> Option<Self> {
        let mut rows = vec![Vec::new()];
        let mut style = Style::default();
        let mut rest = content.chars();
        loop {
            match rest.next()? {
                '\u{1b}' => match rest.next()? {
                    '[' => match control_sequence(&mut rest)? {
                        (parameters, 'm') => style = restyle(style, &parameters)?,
                        (parameters, 'C') => {
                            let skipped = parameters.parse().ok().filter(|n| *n <= 65_535)?;
                            let row = rows.last_mut()?;
                            row.extend(std::iter::repeat_n(NEVER_WRITTEN, skipped));
                        }
                        (parameters, 'H') => {
                            let (row, column) = parameters.split_once(';')?;
                            return Some(Self {
                                rows,
                                cursor: Position {
                                    row: row.parse::<usize>().ok()?.checked_sub(1)?,
                                    column: column.parse::<usize>().ok()?.checked_sub(1)?,
                                },
                            });
                        }
                        _ => return None,
                    },
                    ']' => skip_hyperlink(&mut rest)?,
                    _ => return None,
                },
                '\r' => {
                    if rest.next()? != '\n' {
                        return None;
                    }
                    rows.push(Vec::new());
                }
                glyph if glyph.is_control() => return None,
                glyph => rows.last_mut()?.push(Cell {
                    glyph,
                    dim: style.dim,
                    inverse: style.inverse,
                    background: style.background,
                }),
            }
        }
    }
}

const NEVER_WRITTEN: Cell = Cell {
    glyph: ' ',
    dim: false,
    inverse: false,
    background: None,
};

fn control_sequence(rest: &mut std::str::Chars<'_>) -> Option<(String, char)> {
    let mut parameters = String::new();
    loop {
        match rest.next()? {
            next @ ('0'..='9' | ';' | ':') => parameters.push(next),
            end @ '@'..='~' => return Some((parameters, end)),
            _ => return None,
        }
    }
}

/// Hyperlinks (OSC 8) frame text without changing how it looks.
fn skip_hyperlink(rest: &mut std::str::Chars<'_>) -> Option<()> {
    if rest.next()? != '8' || rest.next()? != ';' {
        return None;
    }
    loop {
        match rest.next()? {
            '\u{7}' => return Some(()),
            '\u{1b}' => return (rest.next()? == '\\').then_some(()),
            _ => {}
        }
    }
}

fn restyle(mut style: Style, parameters: &str) -> Option<Style> {
    let mut codes = parameters.split(';');
    while let Some(code) = codes.next() {
        match code {
            "" | "0" => style = Style::default(),
            "2" => style.dim = true,
            "22" => style.dim = false,
            "7" => style.inverse = true,
            "27" => style.inverse = false,
            "49" => style.background = None,
            "38" => {
                extended_colour(&mut codes)?;
            }
            "48" => style.background = Some(extended_colour(&mut codes)?),
            // The other looks (bold, italic, underline, plain text colours) decide nothing here.
            // Plain background colours do, so they are kept.
            other => {
                if let Ok(number) = other.parse::<u8>() {
                    match number {
                        40..=47 => style.background = Some(Colour::Indexed(number - 40)),
                        100..=107 => style.background = Some(Colour::Indexed(number - 92)),
                        _ => {}
                    }
                } else if !other.starts_with("4:") {
                    return None;
                }
            }
        }
    }
    Some(style)
}

fn extended_colour<'a>(codes: &mut impl Iterator<Item = &'a str>) -> Option<Colour> {
    let mut number = || codes.next()?.parse::<u8>().ok();
    match number()? {
        5 => Some(Colour::Indexed(number()?)),
        2 => Some(Colour::Rgb(number()?, number()?, number()?)),
        _ => None,
    }
}

#[cfg(test)]
#[path = "styled_screen_test.rs"]
mod tests;
