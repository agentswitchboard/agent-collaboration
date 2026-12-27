use super::*;

#[test]
fn only_an_unchanged_file_of_ours_is_ours() {
    for text in ["# Skill\n", "no line end", "", "é — ünïcode\n"] {
        let file = installed(text);
        assert!(file.starts_with(text) && is_ours(&file), "{text:?}");
        for changed in [
            format!("{file}more\n"),
            format!("more {file}"),
            file.replace("sha512:", "sha512:0"),
            file.trim_end().to_owned(),
            text.to_owned(),
        ] {
            assert!(!is_ours(&changed), "{changed:?}");
        }
    }
}

/// A text that shows such a line itself is still told by its last one.
#[test]
fn an_installed_text_inside_another_is_told_by_the_last_line() {
    let inner = installed("inner\n");
    assert!(is_ours(&installed(&inner)));
    assert!(!is_ours(&format!("{}\n", installed(&inner))));
}
