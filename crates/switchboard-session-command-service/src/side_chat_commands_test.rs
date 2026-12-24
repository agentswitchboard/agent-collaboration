use super::{QUESTION_BYTES, context_line};

#[test]
fn an_excerpt_stops_before_a_split_multibyte_character() {
    let prefix = "a".repeat(QUESTION_BYTES - "User: ".len() - 1);
    let line = context_line("User", &format!("{prefix}界"), QUESTION_BYTES);
    assert_eq!(line, format!("User: {prefix}"));
    assert_eq!(context_line("User", "a界", 10), "User: a界");
}
