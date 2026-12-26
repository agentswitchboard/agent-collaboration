use super::{claude_lists_skill, front_matter, injected_commands};

#[test]
fn only_the_mark_false_takes_a_skill_out_of_claudes_list() {
    for (front, listed) in [
        ("user-invocable: false", false),
        ("name: x\nuser-invocable: False # c\nlast: y", false),
        ("user-invocable: true", true),
        ("name: x", true),
        ("description: \"say user-invocable: false\"", true),
        ("metadata:\n  user-invocable: false", true),
        // Not a form that is read here.
        ("user-invocable: *mark", true),
    ] {
        let text = format!("---\n{front}\n---\nbody");
        assert_eq!(claude_lists_skill(&text), listed, "{front}");
    }
    assert!(claude_lists_skill("user-invocable: false"));
}

#[test]
fn front_matter_ends_where_claude_can_end_it() {
    for (text, front) in [
        ("---\na: b\n---\nbody", Some("a: b\n")),
        ("\u{feff}---  \r\na: b\r\n---\r\n", Some("a: b\r\n")),
        ("---\n\n  a: b\n---", Some("  a: b\n")),
        ("---\n---\n", Some("")),
        // Only a mark inside a line ends this one.
        ("---\na: b --- c", Some("a: b ")),
        // The later end gives more to read.
        (
            "---\na: x---y\nhooks: z\n---\n",
            Some("a: x---y\nhooks: z\n"),
        ),
        ("text\n---\na: b\n---", None),
        ("--- a\nb\n---", None),
        ("---\na: b", None),
        ("", None),
    ] {
        assert_eq!(front_matter(text), front, "{text:?}");
    }
}

#[test]
fn commands_in_the_text_are_found_in_both_forms() {
    let found = |text| injected_commands(text).collect::<Vec<_>>();
    assert_eq!(found("!`git diff HEAD`"), ["git diff HEAD"]);
    assert_eq!(found("- a: !`one`\n!`two\nlines`"), ["one", "two\nlines"]);
    assert_eq!(found("```!\nnode x\nnpm y\n```"), ["\nnode x\nnpm y\n"]);
    assert_eq!(found("text ```!go```"), ["go"]);
    for text in [
        "KEY=!`cmd`",
        "`!`",
        "!`",
        "!``",
        "```\ncmd\n```",
        "```!\ncmd",
        "!`  `",
        "Wow!",
    ] {
        assert!(found(text).is_empty(), "{text}");
    }
}
