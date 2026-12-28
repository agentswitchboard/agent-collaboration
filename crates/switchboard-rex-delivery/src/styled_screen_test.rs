use super::{Colour, Position, StyledScreen};

#[test]
fn skipped_cells_styles_links_and_the_cursor_are_read() {
    let screen = StyledScreen::parse(
        "a\u{1b}[2Cb\r\n\u{1b}[0m\u{1b}[2;48;5;8mdim\u{1b}[22;49m!\u{1b}]8;;http://x\u{1b}\\link\u{1b}[2;5H\u{1b}[0m",
    )
    .unwrap();
    let [first, second] = screen.rows.as_slice() else {
        panic!("two rows")
    };
    assert_eq!(first.iter().map(|c| c.glyph).collect::<String>(), "a  b");
    assert_eq!(
        second.iter().map(|c| c.glyph).collect::<String>(),
        "dim!link"
    );
    let (dim, plain) = second.split_at(3);
    assert!(
        dim.iter()
            .all(|c| c.dim && c.background == Some(Colour::Indexed(8)))
    );
    assert!(plain.iter().all(|c| !c.dim && c.background.is_none()));
    assert_eq!(screen.cursor, Position { row: 1, column: 4 });
}

#[test]
fn an_unknown_escape_or_a_missing_cursor_yields_no_screen() {
    for content in [
        "",
        "text",
        "text\u{1b}[0m",
        "\u{1b}[2Jtext\u{1b}[1;1H",
        "\u{1b}(Btext\u{1b}[1;1H",
        "\u{1b}]0;title\u{7}\u{1b}[1;1H",
        "text\u{1b}[H",
        "text\u{1b}[0;1H",
        "a\u{7}\u{1b}[1;1H",
        "a\u{1b}[99999999C\u{1b}[1;1H",
    ] {
        assert!(StyledScreen::parse(content).is_none(), "{content:?}");
    }
}
