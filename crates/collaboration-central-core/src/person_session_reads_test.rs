use super::like_contains_pattern;

/// A title filter is a literal substring: `%`, `_` and `\` in it match
/// themselves, never any text.
#[test]
fn title_filter_escapes_every_like_wildcard() {
    assert_eq!(like_contains_pattern("ship"), "%ship%");
    assert_eq!(like_contains_pattern("50%_done\\"), "%50\\%\\_done\\\\%");
    assert_eq!(like_contains_pattern("%"), "%\\%%");
}
