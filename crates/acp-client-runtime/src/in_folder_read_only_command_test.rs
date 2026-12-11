use super::read_only_command_paths;
use std::path::PathBuf;

fn paths(command: &str) -> Option<Vec<PathBuf>> {
    read_only_command_paths(command)
}

fn named(list: &[&str]) -> Option<Vec<PathBuf>> {
    Some(list.iter().map(PathBuf::from).collect())
}

/// Oracle: tmp/acp-fix-plan.md Workstream 3.3, the a743a460 shape: an
/// absolute `cd`, a relative read joined onto it, and a trailing `&`. The
/// wrong build (before this change) reads any `&`, quote or `cd` as
/// unreadable and names nothing.
#[test]
fn a_cd_chain_joins_relative_reads_onto_the_folder_it_moved_to() {
    assert_eq!(
        paths("cd /home/.claude/plugins/cache/sunstack/skills && cat role-implementer/SKILL.md &"),
        named(&[
            "/home/.claude/plugins/cache/sunstack/skills",
            "/home/.claude/plugins/cache/sunstack/skills/role-implementer/SKILL.md",
        ])
    );
    assert_eq!(
        paths("cd /a && cd b && ls"),
        named(&["/a", "/a/b", "/a/b"]),
        "a relative cd moves on from the last folder and ls reads it"
    );
}

/// Oracle: Workstream 3.3, search patterns are data and the listed count and
/// value options are read with their values; quoted words are literal.
#[test]
fn patterns_and_listed_options_are_read_by_their_program() {
    let cases: [(&str, Option<Vec<PathBuf>>); 9] = [
        (r"grep -v 'a\|b' /r/src/a.rs", named(&["/r/src/a.rs"])),
        ("grep -rn \"needle here\" /r/src", named(&["/r/src"])),
        ("grep -e x -e y /r/f", named(&["/r/f"])),
        ("head -n 20 /r/f", named(&["/r/f"])),
        ("tail -20 /r/f", named(&["/r/f"])),
        ("rg -n -g '*.rs' needle /r", named(&["/r"])),
        ("ls -la '/r/with space'", named(&["/r/with space"])),
        ("wc -l /r/a /r/b", named(&["/r/a", "/r/b"])),
        ("cd /r && rg needle", named(&["/r", "/r"])),
    ];
    for (command, expected) in cases {
        assert_eq!(paths(command), expected, "{command}");
    }
}

/// Oracle: Workstream 3.3, "any non-read-only command, redirection,
/// command/process substitution, `$` expansion, glob, or unknown flag still
/// fails closed". Each of these must not read as a read-only line.
#[test]
fn anything_beyond_read_only_programs_is_not_a_read_only_line() {
    for command in [
        "cat $(pwd)/x",
        "cat `pwd`/x",
        "cat /r/a > /home/.claude/plugins/x",
        "cat < /r/a",
        "cat $HOME/x",
        "cat \"$HOME\"/x",
        "cat /r/*.rs",
        "cat ~/x",
        "cat /r/a | sh",
        "cat /r/a; rm /r/a",
        "cat /r/a || true",
        "cat /r/a & rm /r/b",
        "rm /r/a",
        "cat /r/a && rm /r/a",
        "grep -f /etc/patterns /r/a",
        "grep -R x /r",
        "rg -L x /r",
        "rg --pre /bin/sh x /r",
        "tail -f /r/log",
        "head -n many /r/f",
        "cd - && cat x",
        "cd && cat x",
        "cd /a /b",
        "cat relative/file",
        "grep needle",
        "ls",
        "cat /r/{a,b}",
        "echo /r/a",
        "cat 'unterminated",
        "cat \"/r/a\\\"\"",
        "VAR=1 cat /r/a",
        "",
    ] {
        assert_eq!(paths(command), None, "{command:?}");
    }
}
