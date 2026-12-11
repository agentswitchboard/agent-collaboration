//! The work-roots hook reads a Bash command the way a shell does (the
//! v0.1.181 false-ask fix): quoting decides what expands, redirections are
//! operators, a grep or rg pattern is data, and a sed or awk script is
//! scanned for the files it touches. Oracle for every case: the design's
//! proof table, rows 1 to 20, and its three properties.

use super::{Answered, HookRig, answer, answer_with_env, bash_call, rig};
use hegel::generators as gs;
use std::path::Path;

/// What the hook answers for `command` run in `cwd`, with the rig's one root.
fn answered_in(rig: &HookRig, cwd: &Path, command: &str) -> Answered {
    answer(
        rig,
        std::slice::from_ref(&rig.inside),
        &bash_call(cwd, command),
    )
}

/// The reason the hook gave for asking about `command`; panics when it gave
/// no answer.
fn ask_reason(rig: &HookRig, cwd: &Path, command: &str) -> String {
    match answered_in(rig, cwd, command) {
        Answered::Ask(reason) => reason,
        Answered::Nothing => panic!("asks: {command}"),
    }
}

const UNREADABLE: &str = "can't be read for certain";
const OUTSIDE_THE_ROOTS: &str = "outside the Router's work roots";

/// Rows 1 and 2: `2>&1` duplicates a descriptor and `2>/dev/null` writes to a
/// device, so neither names a file.
#[test]
fn descriptor_duplications_and_device_redirections_name_no_file() {
    // Arrange
    let rig = rig();
    let commands = ["cargo test 2>&1", "ls ./src 2>/dev/null"];

    for command in commands {
        // Act
        let answered = answered_in(&rig, &rig.inside, command);

        // Assert
        assert_eq!(answered, Answered::Nothing, "no answer: {command}");
    }
}

/// Rows 3 and 4: a file redirection after a duplication, and `&>` / `>&`
/// into a file, still name the outside file.
#[test]
fn a_redirection_into_an_outside_file_asks_naming_it() {
    // Arrange
    let rig = rig();
    let log = rig.outside.join("log").display().to_string();
    let file = rig.outside.join("x").display().to_string();
    let commands = [
        (format!("cmd 2>&1 > {log}"), &log),
        (format!("echo hi &> {file}"), &file),
        (format!("echo hi >& {file}"), &file),
    ];

    for (command, named) in &commands {
        // Act
        let reason = ask_reason(&rig, &rig.inside, command);

        // Assert
        assert!(
            reason.contains(named.as_str()) && reason.contains(OUTSIDE_THE_ROOTS),
            "{command}: {reason}"
        );
    }
}

/// Rows 5, 8, 9 and 10: a search pattern (the first operand, or an -e value)
/// is data, as is the value of a value-taking option; a pattern file is a
/// path.
#[test]
fn search_patterns_are_data_and_pattern_files_are_paths() {
    // Arrange
    let rig = rig();
    let quiet = [
        "grep -E '^foo$' src/a.rs",
        "grep -rn '/etc/passwd' src",
        "rg -g '*.rs' -A 3 'fn main' crates",
    ];
    let pattern_file = format!("grep -f {}/patterns src", rig.outside.display());

    // Act
    let quiet_answers = quiet.map(|command| (command, answered_in(&rig, &rig.inside, command)));
    let reason = ask_reason(&rig, &rig.inside, &pattern_file);

    // Assert
    for (command, answered) in quiet_answers {
        assert_eq!(answered, Answered::Nothing, "no answer: {command}");
    }
    assert!(reason.contains(OUTSIDE_THE_ROOTS), "{reason}");
}

/// Rows 6 and 7: an awk program and a sed script are programs, not paths,
/// and their `$`, `<` and `>` are their own.
#[test]
fn sed_and_awk_scripts_are_programs_not_paths() {
    // Arrange
    let rig = rig();
    let commands = [
        "awk '{print $1}' notes.md",
        "sed -e 's/<[^>]*>//g' page.html",
    ];

    for command in commands {
        // Act
        let answered = answered_in(&rig, &rig.inside, command);

        // Assert
        assert_eq!(answered, Answered::Nothing, "no answer: {command}");
    }
}

/// Rows 11 to 14: a sed w command or s///w flag, an in-place edit and an awk
/// print redirected to a string each name the outside file they write.
#[test]
fn sed_and_awk_scripts_writing_an_outside_file_ask() {
    // Arrange
    let rig = rig();
    let file = rig.outside.join("x").display().to_string();
    let edited = rig.outside.join("file").display().to_string();
    let commands = [
        (format!("sed -n 'w {file}' notes.md"), &file),
        (format!("sed 's/a/b/w {file}' notes.md"), &file),
        (format!("sed -i 's/a/b/' {edited}"), &edited),
        (format!("awk '{{print > \"{file}\"}}' notes.md"), &file),
    ];

    for (command, named) in &commands {
        // Act
        let reason = ask_reason(&rig, &rig.inside, command);

        // Assert
        assert!(
            reason.contains(named.as_str()) && reason.contains(OUTSIDE_THE_ROOTS),
            "{command}: {reason}"
        );
    }
}

/// Rows 15, 16 and 19: awk's system(), an unset variable, a command
/// substitution and a process substitution can't be read, so they ask.
#[test]
fn commands_that_run_or_expand_what_it_cannot_see_ask() {
    // Arrange
    let rig = rig();
    let commands = [
        "awk '{system(\"rm x\")}' notes.md",
        "echo \"$UNSET_VAR_X\"",
        "echo $(pwd)",
        "echo `pwd`",
        "diff <(ls a) <(ls b)",
    ];

    for command in commands {
        // Act
        let reason = ask_reason(&rig, &rig.inside, command);

        // Assert
        assert!(reason.contains(UNREADABLE), "{command}: {reason}");
    }
}

/// Row 17: a single-quoted `$(...)` and backticks are literal text.
#[test]
fn single_quoted_substitutions_are_literal() {
    // Arrange
    let rig = rig();

    // Act
    let answered = answered_in(&rig, &rig.inside, "echo '$(pwd) and `pwd`'");

    // Assert
    assert_eq!(answered, Answered::Nothing);
}

/// Row 18: a heredoc's body is data up to its delimiter line; without that
/// line the heredoc is unterminated and asks.
#[test]
fn a_heredoc_body_is_data_until_its_delimiter() {
    // Arrange
    let rig = rig();
    let body = rig.outside.join("x").display().to_string();
    let closed = format!("cat <<EOF\n{body}\nEOF");
    let unterminated = format!("cat <<EOF\n{body}");

    // Act
    let closed_answer = answered_in(&rig, &rig.inside, &closed);
    let unterminated_reason = ask_reason(&rig, &rig.inside, &unterminated);

    // Assert
    assert_eq!(closed_answer, Answered::Nothing);
    assert!(
        unterminated_reason.contains(UNREADABLE),
        "{unterminated_reason}"
    );
}

/// Row 20: from a working folder outside the roots, `2>&1` is not a write; a
/// redirection into a file is; and a read-only search still asks for the
/// outside path it names.
#[test]
fn outside_the_roots_a_descriptor_duplication_is_not_a_write() {
    // Arrange
    let rig = rig();
    let search = format!("grep -E 'x$' {}/f", rig.outside.display());

    // Act
    let duplicated = answered_in(&rig, &rig.outside, "ls 2>&1");
    let redirected = ask_reason(&rig, &rig.outside, "ls > out.txt");
    let searched = ask_reason(&rig, &rig.outside, &search);

    // Assert
    assert_eq!(duplicated, Answered::Nothing, "ls 2>&1 only reads");
    assert!(redirected.contains("the command runs in"), "{redirected}");
    assert!(searched.contains(OUTSIDE_THE_ROOTS), "{searched}");
}

/// Rule 4 (the Verifier's findings on 4c885a280 and 655f5aa11): in awk, `<`
/// names a file only as `getline`'s input, into nothing, a variable, an
/// array element or a field; anywhere else it is a comparison, and a string
/// compared with it is data.
#[test]
fn awk_reads_a_file_only_through_getline() {
    // Arrange
    let rig = rig();
    let marker = rig.outside.join("marker").display().to_string();
    let compared = format!("awk 'BEGIN {{ if (\"a\" < \"{marker}\") print \"ok\" }}'");
    let reads = ["", "x ", "a[1] ", "$1 "]
        .map(|target| format!("awk 'BEGIN {{ getline {target}< \"{marker}\" }}'"));

    // Act
    let comparison = answered_in(&rig, &rig.inside, &compared);
    let reasons = reads
        .iter()
        .map(|read| (read, ask_reason(&rig, &rig.inside, read)))
        .collect::<Vec<_>>();

    // Assert
    assert_eq!(comparison, Answered::Nothing, "{compared}");
    for (read, reason) in reasons {
        assert!(
            reason.contains(&marker) && reason.contains(OUTSIDE_THE_ROOTS),
            "{read}: {reason}"
        );
    }
}

/// Rule 2 (the Verifier's finding on 655f5aa11): any quoting in a heredoc
/// delimiter, even an empty `""` or `''`, makes the body literal, so what
/// would otherwise be an unreadable expansion in it gets no answer.
#[test]
fn a_heredoc_delimiter_with_any_quoting_keeps_its_body_literal() {
    // Arrange
    let rig = rig();
    let commands = [
        "cat <<\"\"EOF\n$UNSET_VAR_X ${#x}\nEOF",
        "cat <<''EOF\n$UNSET_VAR_X ${#x}\nEOF",
        "cat <<EOF''\n$UNSET_VAR_X ${#x}\nEOF",
        "cat <<\\EOF\n$UNSET_VAR_X ${#x}\nEOF",
    ];

    for command in commands {
        // Act
        let answered = answered_in(&rig, &rig.inside, command);

        // Assert
        assert_eq!(answered, Answered::Nothing, "no answer: {command}");
    }
}

/// Rule 1 (the Verifier's finding on 4c885a280): a command word, a leading
/// assignment's value and an unquoted heredoc's body are expanded too, so an
/// unset variable or a `$` form other than `$NAME`/`${NAME}` there can't be
/// read and asks; a set variable, single quotes and a quoted heredoc
/// delimiter read cleanly.
#[test]
fn every_expanded_position_fails_closed_on_what_it_cannot_expand() {
    // Arrange
    let rig = rig();
    let unreadable = [
        "$UNSET_COMMAND_X --version",
        "UNSET_ASSIGNMENT_X=$UNSET_VAR_X ls",
        "cat <<EOF\n${#UNSET_VAR_X}\nEOF",
        "cat <<EOF\n$UNSET_VAR_X\nEOF",
    ];
    let readable = [
        "HOME_COPY=$HOME ls",
        "SCRIPT='$UNSET_VAR_X' ls",
        "cat <<EOF\n$HOME and \\$UNSET_VAR_X\nEOF",
        "cat <<'EOF'\n${#x} $(pwd) $UNSET_VAR_X\nEOF",
    ];

    for command in unreadable {
        // Act
        let reason = ask_reason(&rig, &rig.inside, command);

        // Assert
        assert!(reason.contains(UNREADABLE), "{command}: {reason}");
    }
    for command in readable {
        // Act
        let answered = answered_in(&rig, &rig.inside, command);

        // Assert
        assert_eq!(answered, Answered::Nothing, "no answer: {command}");
    }
}

/// Rule 4 (the Reviewer's finding 1 on aa1210509): getline's input must be
/// a plain string on its own, after any target (a nested subscript
/// included); a variable, an escaped string or a concatenation can't be read
/// and asks, while a comparison stays data.
#[test]
fn awk_getline_input_that_is_not_a_plain_string_asks() {
    // Arrange
    let rig = rig();
    let marker = rig.outside.join("marker").display().to_string();
    let unreadable = [
        format!("awk 'BEGIN {{ f = \"{marker}\"; getline < f }}'"),
        "awk 'BEGIN { getline line < \"a\\tb\" }'".to_owned(),
        "awk 'BEGIN { getline < \"dir/\" name }'".to_owned(),
    ];
    let nested = format!("awk 'BEGIN {{ getline a[b[1]] < \"{marker}\" }}'");
    let comparison = "awk 'BEGIN { if (x < y) print \"ok\" }'";

    // Act
    let reasons = unreadable
        .iter()
        .map(|command| (command, ask_reason(&rig, &rig.inside, command)))
        .collect::<Vec<_>>();
    let nested_reason = ask_reason(&rig, &rig.inside, &nested);
    let compared = answered_in(&rig, &rig.inside, comparison);

    // Assert
    for (command, reason) in reasons {
        assert!(reason.contains(UNREADABLE), "{command}: {reason}");
    }
    assert!(
        nested_reason.contains(&marker) && nested_reason.contains(OUTSIDE_THE_ROOTS),
        "{nested}: {nested_reason}"
    );
    assert_eq!(compared, Answered::Nothing, "{comparison}");
}

/// Rule 2 (the Reviewer's finding 2 on aa1210509): a redirection opens
/// exactly its expanded target. A URL-like name is still a file, an unquoted
/// glob can't be read, a quoted one is a literal name, and an expanded
/// descriptor number duplicates a descriptor.
#[test]
fn a_redirection_opens_exactly_its_expanded_target() {
    // Arrange
    let rig = rig();
    let variables = [("DESCRIPTOR_X", "1")];

    // Act
    let url_like = ask_reason(&rig, &rig.inside, "echo hi > ../outside/a://b");
    let glob = ask_reason(&rig, &rig.inside, "echo hi > out*");
    let quoted_glob = answered_in(&rig, &rig.inside, "echo hi > 'out*'");
    let descriptor = answer_with_env(
        &rig,
        std::slice::from_ref(&rig.inside),
        &bash_call(&rig.outside, "ls 2>&$DESCRIPTOR_X"),
        &variables,
    );

    // Assert
    assert!(url_like.contains(OUTSIDE_THE_ROOTS), "{url_like}");
    assert!(glob.contains(UNREADABLE), "{glob}");
    assert_eq!(quoted_glob, Answered::Nothing, "a quoted glob is a name");
    assert_eq!(descriptor, Answered::Nothing, "2>&$DESCRIPTOR_X duplicates");
}

/// Rules 1 and 3 (the Reviewer's finding 3 on aa1210509): every word is
/// expanded before a program reads it, a variable name ends at its quoting,
/// and an expansion that could change the arguments (an unquoted value that
/// splits or globs, an unquoted empty word, a brace expansion, an unset
/// variable in an option) asks.
#[test]
fn arguments_are_expanded_with_their_quoting_before_programs_read_them() {
    // Arrange
    let rig = rig();
    let marker = rig.outside.join("marker").display().to_string();
    let variables = [
        ("QUOTED_X", "x"),
        ("SPLIT_X", "a b"),
        ("GLOB_X", "*"),
        ("EMPTY_X", ""),
        ("PATTERN_OPTION_X", "-e"),
    ];
    let readable = [
        "printf '%s\\n' $QUOTED_X\"bar\"".to_owned(),
        "printf '%s\\n' \"$QUOTED_X\"'bar'".to_owned(),
        "cat \"$SPLIT_X\"".to_owned(),
        format!("grep $PATTERN_OPTION_X {marker} src"),
    ];
    let unreadable = [
        "cat $SPLIT_X",
        "cat $GLOB_X",
        "sed $EMPTY_X 'w x' notes.md",
        // A `{a,b}` list expands now (provider_work_roots_read_only_test.rs);
        // a sequence still can't be read.
        "cp a.txt {1..5}",
        "ls -l$UNSET_VAR_X",
    ];
    let judged = |command: &str| {
        answer_with_env(
            &rig,
            std::slice::from_ref(&rig.inside),
            &bash_call(&rig.inside, command),
            &variables,
        )
    };

    for command in &readable {
        // Act
        let answered = judged(command);

        // Assert
        assert_eq!(answered, Answered::Nothing, "no answer: {command}");
    }
    for command in unreadable {
        // Act
        let answered = judged(command);

        // Assert
        let Answered::Ask(reason) = answered else {
            panic!("asks: {command}");
        };
        assert!(reason.contains(UNREADABLE), "{command}: {reason}");
    }
}

/// Rule 1 (the Verifier's finding on c174750a7): an empty expansion with an
/// empty quote beside it (`$EMPTY""`, `$EMPTY''`) stays one empty argument,
/// so it reads cleanly; a wholly unquoted `$EMPTY` is dropped, shifting the
/// arguments after it, and asks.
#[test]
fn an_empty_expansion_is_dropped_only_from_a_wholly_unquoted_word() {
    // Arrange
    let rig = rig();
    let variables = [("EMPTY_X", "")];
    let kept = [
        "printf '%s\\n' $EMPTY_X\"\" done",
        "printf '%s\\n' $EMPTY_X'' done",
    ];
    let dropped = "printf '%s\\n' $EMPTY_X done";
    let judged = |command: &str| {
        answer_with_env(
            &rig,
            std::slice::from_ref(&rig.inside),
            &bash_call(&rig.inside, command),
            &variables,
        )
    };

    // Act
    let kept_answers = kept.map(|command| (command, judged(command)));
    let dropped_answer = judged(dropped);

    // Assert
    for (command, answered) in kept_answers {
        assert_eq!(answered, Answered::Nothing, "no answer: {command}");
    }
    let Answered::Ask(reason) = dropped_answer else {
        panic!("asks: {dropped}");
    };
    assert!(reason.contains(UNREADABLE), "{dropped}: {reason}");
}

/// Rule 4 (the Reviewer's re-review of 1ccefe7ac): getline's target may span
/// lines inside its brackets, and a backslash-newline continues the line
/// before its `<`, as awk reads them. A multiline target reading standard
/// input stays quiet; a continued `<` still names its file, or asks when
/// that isn't a plain string.
#[test]
fn awk_getline_reads_multiline_targets_and_continued_lines_as_awk_does() {
    // Arrange
    let rig = rig();
    let marker = rig.outside.join("marker").display().to_string();
    let multiline_stdin = "printf 'ok\\n' | awk '{ getline a[1,\n2]; print a[1,2] }'";
    let continued_file = format!("awk 'BEGIN {{ getline \\\n< \"{marker}\" }}'");
    let continued_variable = "awk 'BEGIN { getline x \\\n< f }'";

    // Act
    let stdin = answered_in(&rig, &rig.inside, multiline_stdin);
    let file = ask_reason(&rig, &rig.inside, &continued_file);
    let variable = ask_reason(&rig, &rig.inside, continued_variable);

    // Assert
    assert_eq!(stdin, Answered::Nothing, "{multiline_stdin}");
    assert!(
        file.contains(&marker) && file.contains(OUTSIDE_THE_ROOTS),
        "{continued_file}: {file}"
    );
    assert!(
        variable.contains(UNREADABLE),
        "{continued_variable}: {variable}"
    );
}

/// Rule 4 (the Reviewer's re-review of ae4466f48): a regular expression in
/// getline's target is read as awk reads it (escapes and bracket
/// expressions included), so a `#` inside it is not a comment and the
/// target stays quiet reading standard input; a `/` after an operand still
/// divides, so the file after such a target is still named.
#[test]
fn awk_getline_targets_read_regular_expressions_as_awk_does() {
    // Arrange
    let rig = rig();
    let marker = rig.outside.join("marker").display().to_string();
    let stdin_reads = [
        "printf '%s\\n' ok | awk 'BEGIN { getline a[/#/]; print a[0] }'",
        "printf '%s\\n' ok | awk 'BEGIN { getline a[/[]#]/]; print a[0] }'",
        "printf '%s\\n' ok | awk 'BEGIN { getline a[/\\/#/]; print a[0] }'",
    ];
    let divided = format!("awk 'BEGIN {{ i = 4; getline a[i / 2] < \"{marker}\" }}'");

    // Act
    let quiet = stdin_reads.map(|command| (command, answered_in(&rig, &rig.inside, command)));
    let reason = ask_reason(&rig, &rig.inside, &divided);

    // Assert
    for (command, answered) in quiet {
        assert_eq!(answered, Answered::Nothing, "no answer: {command}");
    }
    assert!(
        reason.contains(&marker) && reason.contains(OUTSIDE_THE_ROOTS),
        "{divided}: {reason}"
    );
}

/// Rule 4 (the Verifier's finding on 6a3dc87b3): a postfix `++` or `--`
/// leaves an operand before a `/` in getline's target, so it divides; the
/// target reading standard input stays quiet and the file after it is named.
/// A prefix `++i` still reads.
#[test]
fn awk_getline_targets_divide_after_a_postfix_increment() {
    // Arrange
    let rig = rig();
    let marker = rig.outside.join("marker").display().to_string();
    let stdin_reads = [
        "printf '%s\\n' ok | awk 'BEGIN { i = 4; getline a[i++ / 2]; print a[2] }'",
        "printf '%s\\n' ok | awk 'BEGIN { i = 4; getline a[i-- / 2]; print a[2] }'",
        "printf '%s\\n' ok | awk 'BEGIN { i = 4; getline a[++i / 2]; print a[2] }'",
        // A backslash-newline before the `/` only continues the line.
        "printf '%s\\n' ok | awk 'BEGIN { i = 4; getline a[i++ \\\n/ 2]; print a[2] }'",
        "printf '%s\\n' ok | awk 'BEGIN { i = 4; getline a[i \\\n/ 2]; print a[2] }'",
        // ...and skips nothing after it: the `]` right after it still closes.
        "printf '%s\\n' ok | awk 'BEGIN { i = 4; getline a[i \\\n]; print a[4] }'",
    ];
    let file_read = format!("awk 'BEGIN {{ i = 4; getline a[i++ / 2] < \"{marker}\" }}'");

    // Act
    let quiet = stdin_reads.map(|command| (command, answered_in(&rig, &rig.inside, command)));
    let reason = ask_reason(&rig, &rig.inside, &file_read);

    // Assert
    for (command, answered) in quiet {
        assert_eq!(answered, Answered::Nothing, "no answer: {command}");
    }
    assert!(
        reason.contains(&marker) && reason.contains(OUTSIDE_THE_ROOTS),
        "{file_read}: {reason}"
    );
}

/// Rules 1 and 5 (the Reviewer's re-review of 1ccefe7ac): a `--flag=~/value`
/// is taken as a path under home only when its `~` was written unquoted; a
/// single-, double- or backslash-quoted `~` is the literal text the program
/// receives.
#[test]
fn a_tilde_after_an_option_equals_means_home_only_when_unquoted() {
    // Arrange
    let rig = rig();
    let home_word = rig.home.join("word").display().to_string();
    let quoted = [
        "printf '%s\\n' '--label=~/word'",
        "printf '%s\\n' \"--label=~/word\"",
        "printf '%s\\n' --label=\\~/word",
    ];
    let bare = "printf '%s\\n' --label=~/word";

    // Act
    let quoted_answers = quoted.map(|command| (command, answered_in(&rig, &rig.inside, command)));
    let reason = ask_reason(&rig, &rig.inside, bare);

    // Assert
    for (command, answered) in quoted_answers {
        assert_eq!(answered, Answered::Nothing, "no answer: {command}");
    }
    assert!(
        reason.contains(&home_word) && reason.contains(OUTSIDE_THE_ROOTS),
        "{bare}: {reason}"
    );
}

/// Rule 2 (the Reviewer's finding 4 on aa1210509): an unquoted heredoc joins
/// a backslash-newline before it looks for its delimiter and expands a line;
/// a quoted one keeps both lines, so the same text never ends it.
#[test]
fn an_unquoted_heredoc_joins_continued_lines_before_its_delimiter() {
    // Arrange
    let rig = rig();
    let continued_delimiter = "cat <<EOF\nok\nE\\\nOF";
    let continued_expansion = "cat <<EOF\n$\\\nHOME\nEOF";
    let quoted_control = "cat <<'EOF'\nok\nE\\\nOF";

    // Act
    let delimiter = answered_in(&rig, &rig.inside, continued_delimiter);
    let expansion = answered_in(&rig, &rig.inside, continued_expansion);
    let control = ask_reason(&rig, &rig.inside, quoted_control);

    // Assert
    assert_eq!(delimiter, Answered::Nothing, "{continued_delimiter}");
    assert_eq!(expansion, Answered::Nothing, "{continued_expansion}");
    assert!(control.contains("an unterminated heredoc"), "{control}");
}

/// Commands that name only paths inside the rig's root.
const INSIDE_ONLY_COMMANDS: [&str; 5] = [
    "cargo test",
    "ls ./src",
    "grep -E '^foo$' src/a.rs",
    "awk '{print $1}' notes.md",
    "sed -e 's/a/b/' notes.md",
];

/// Printable ASCII text with none of `excluded`, whose first character is
/// not `-` (so a program reads it as an operand, not an option).
fn draw_text(case: &hegel::TestCase, excluded: &str) -> String {
    let alphabet: Vec<char> = (' '..='~').filter(|c| !excluded.contains(*c)).collect();
    let length = case.draw(gs::integers::<u8>().max_value(24));
    (0..length)
        .map(|position| {
            loop {
                let last = u8::try_from(alphabet.len() - 1).expect("a short alphabet");
                let character =
                    alphabet[usize::from(case.draw(gs::integers::<u8>().max_value(last)))];
                if position > 0 || character != '-' {
                    break character;
                }
            }
        })
        .collect()
}

/// Property (a): any printable text single-quoted as a grep pattern, or as
/// an awk program, is literal, so it never makes the command unreadable.
/// The awk text leaves out `"`, `/`, `|` and `@`: they open the strings,
/// regular expressions, pipes and directives rule 4 judges on purpose.
#[hegel::test(seed = Some(2026120701), test_cases = 30)]
fn single_quoted_patterns_and_programs_are_always_readable(case: hegel::TestCase) {
    // Arrange
    let rig = rig();
    let pattern = draw_text(&case, "'");
    let program = draw_text(&case, "'\"/|@");

    // Act
    let searched = answered_in(&rig, &rig.inside, &format!("grep '{pattern}' notes.md"));
    let scanned = answered_in(&rig, &rig.inside, &format!("awk '{program}' notes.md"));

    // Assert
    assert_eq!(searched, Answered::Nothing, "grep '{pattern}'");
    assert_eq!(scanned, Answered::Nothing, "awk '{program}'");
}

/// Property (b): appending `N>&M` to a command that names only inside paths
/// never changes the answer, from a working folder inside or outside.
#[hegel::test(seed = Some(2026120702), test_cases = 30)]
fn appending_a_descriptor_duplication_never_changes_the_answer(case: hegel::TestCase) {
    // Arrange
    let rig = rig();
    let last = u8::try_from(INSIDE_ONLY_COMMANDS.len() - 1).expect("few commands");
    let command =
        INSIDE_ONLY_COMMANDS[usize::from(case.draw(gs::integers::<u8>().max_value(last)))];
    let from = case.draw(gs::integers::<u16>().max_value(999));
    let to = case.draw(gs::integers::<u16>().max_value(999));
    let cwd = if case.draw(gs::integers::<u8>().max_value(1)) == 0 {
        rig.inside.clone()
    } else {
        rig.outside.clone()
    };

    // Act
    let plain = answered_in(&rig, &cwd, command);
    let duplicated = answered_in(&rig, &cwd, &format!("{command} {from}>&{to}"));

    // Assert
    assert_eq!(plain, duplicated, "{command} {from}>&{to}");
}

/// Property (c): a command whose redirection target lies outside the root
/// always asks, naming that target, whatever the operator or spacing.
#[hegel::test(seed = Some(2026120703), test_cases = 30)]
fn a_redirection_target_outside_the_root_always_asks(case: hegel::TestCase) {
    // Arrange
    let rig = rig();
    let operators = [
        "<", ">", ">>", ">|", "&>", "&>>", "<>", ">&", "2>", "1>>", "0<",
    ];
    let last = u8::try_from(INSIDE_ONLY_COMMANDS.len() - 1).expect("few commands");
    let command =
        INSIDE_ONLY_COMMANDS[usize::from(case.draw(gs::integers::<u8>().max_value(last)))];
    let last = u8::try_from(operators.len() - 1).expect("few operators");
    let operator = operators[usize::from(case.draw(gs::integers::<u8>().max_value(last)))];
    let segments = case.draw(gs::integers::<u8>().min_value(1).max_value(3));
    let name = (0..segments)
        .map(|_| format!("d{}", case.draw(gs::integers::<u32>())))
        .collect::<Vec<_>>()
        .join("/");
    let target = if case.draw(gs::integers::<u8>().max_value(1)) == 0 {
        format!("{}/{name}", rig.outside.display())
    } else {
        format!("../outside/{name}")
    };
    let space = if case.draw(gs::integers::<u8>().max_value(1)) == 0 {
        ""
    } else {
        " "
    };
    let redirected = format!("{command} {operator}{space}{target}");

    // Act
    let reason = ask_reason(&rig, &rig.inside, &redirected);

    // Assert
    assert!(
        reason.contains(&name) && reason.contains(OUTSIDE_THE_ROOTS),
        "{redirected}: {reason}"
    );
}
