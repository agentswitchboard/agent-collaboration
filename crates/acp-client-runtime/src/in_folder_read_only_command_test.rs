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
        paths("cd /a && cd /a/b && ls"),
        named(&["/a", "/a/b", "/a/b"]),
        "an absolute second cd moves on and ls reads where it landed"
    );
}

/// Oracle: Reviewer F2 on e8ff10184 and Workstream 3.3 ("paths the reader
/// can place certainly"): after an accepted absolute `cd`, a relative `cd`
/// may land elsewhere through `CDPATH` and `cd -` goes to `OLDPWD`, so the
/// line is not a read-only line. The wrong build joined both onto the
/// remembered folder.
#[test]
fn a_cd_whose_landing_the_line_does_not_show_is_unreadable() {
    for command in [
        "cd /a && cd sub && cat f",
        "cd /a && cd - && cat f",
        "cd /a && cd ./sub && cat f",
        "cd /a && cd .. && cat f",
        "cd sub && cat f",
    ] {
        assert_eq!(paths(command), None, "{command}");
    }
}

/// Oracle: Reviewer F1 on e8ff10184 and Workstream 3.3 ("every outside read
/// refused with its path"): in `rg --files` mode there is no pattern, so
/// every operand is a folder it lists. The wrong build dropped the first
/// operand as a pattern and fell back to the `cd` folder, never checking it.
#[test]
fn rg_files_mode_keeps_every_operand_as_a_path() {
    assert_eq!(
        paths("cd /allowed && rg --files /outside"),
        named(&["/allowed", "/outside"])
    );
    assert_eq!(
        paths("cd /allowed && rg --files sub /other"),
        named(&["/allowed", "/allowed/sub", "/other"])
    );
    assert_eq!(
        paths("cd /allowed && rg --files"),
        named(&["/allowed", "/allowed"]),
        "with no operand it lists the cd folder"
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
