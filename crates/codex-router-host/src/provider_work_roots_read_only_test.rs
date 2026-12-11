//! The work-roots hook's read side and its shell-reading fixes
//! (tmp/acp-fix-plan.md Workstream 2): read-only commands may read the
//! agents' skill folders and nothing may write them, `cd` moves the folder
//! later relative paths are judged in, a `{a,b}` list is expanded and each
//! word judged, and a `#` comment is not a quote.

use super::{Answered, HookRig, answer_with_read_only, bash_call, rig, write_call};
use hegel::generators as gs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const UNREADABLE: &str = "can't be read for certain";
const OUTSIDE_THE_ROOTS: &str = "outside the Router's work roots";
const READ_ONLY_FOLDER: &str = "may read but not write";

/// The rig's home with an installed skill: its plugins folder and the
/// skill's folder.
fn installed_skill(rig: &HookRig) -> (PathBuf, PathBuf) {
    let plugins = rig.home.join(".claude/plugins");
    let skill = plugins.join("cache/sunstack/skills/role-implementer");
    std::fs::create_dir_all(&skill).expect("skill folder");
    std::fs::write(skill.join("SKILL.md"), "skill").expect("skill file");
    (plugins, skill)
}

/// The answer for `command` run in `cwd` with `roots` and the rig's plugins
/// folder as its one read-only root.
fn judged(rig: &HookRig, roots: &[PathBuf], cwd: &Path, command: &str) -> Answered {
    let (plugins, _) = installed_skill(rig);
    answer_with_read_only(
        rig,
        roots,
        std::slice::from_ref(&plugins),
        &bash_call(cwd, command),
        &[],
    )
}

fn reason(answered: Answered, command: &str) -> String {
    match answered {
        Answered::Ask(reason) => reason,
        Answered::Nothing => panic!("asks: {command}"),
    }
}

/// Oracle: Workstream 2.1 and the a743a460 failure: reading an installed
/// skill (directly, by listing, or through `cd ... && cat ... &`) gets no
/// answer; without the read-only root the same read asks. The wrong build
/// checks reads against the writable roots only.
#[test]
fn a_read_only_command_may_read_an_installed_skill() {
    // Arrange
    let rig = rig();
    let roots = [rig.inside.clone()];
    let (plugins, skill) = installed_skill(&rig);
    let reads = [
        format!("cat {}/SKILL.md", skill.display()),
        format!("ls -la {}/cache", plugins.display()),
        format!("cd {} && cat SKILL.md &", skill.display()),
        "cat ~/.claude/plugins/cache/sunstack/skills/role-implementer/SKILL.md".to_owned(),
    ];

    for command in &reads {
        // Act
        let with_root = judged(&rig, &roots, &rig.inside, command);
        let from_outside = judged(&rig, &roots, &rig.outside, command);
        let without_root =
            answer_with_read_only(&rig, &roots, &[], &bash_call(&rig.inside, command), &[]);

        // Assert
        assert_eq!(with_root, Answered::Nothing, "no answer: {command}");
        assert_eq!(
            from_outside,
            Answered::Nothing,
            "a read runs anywhere: {command}"
        );
        assert!(
            reason(without_root, command).contains(OUTSIDE_THE_ROOTS),
            "without the read-only root it asks: {command}"
        );
    }
}

/// Oracle: Workstream 2.1, "writing/deleting/redirecting into
/// ~/.claude/plugins (Write, rm, mv, > redirect, sed -i) MUST still ask",
/// naming the skill folder rule. The wrong build lets the read-only roots
/// cover a command that could write.
#[test]
fn every_write_into_a_skill_folder_asks() {
    // Arrange
    let rig = rig();
    let roots = [rig.inside.clone()];
    let (plugins, skill) = installed_skill(&rig);
    let file = skill.join("SKILL.md").display().to_string();
    let writes = [
        format!("rm {file}"),
        format!("mv {file} {file}.old"),
        format!("echo x > {}/x", plugins.display()),
        format!("cat {file} > {}/copy", plugins.display()),
        format!("sed -i '' 's/a/b/' {file}"),
        format!("cd {} && touch new", skill.display()),
    ];

    for command in &writes {
        // Act
        let answered = judged(&rig, &roots, &rig.inside, command);

        // Assert
        let reason = reason(answered, command);
        assert!(reason.contains(READ_ONLY_FOLDER), "{command}: {reason}");
    }
    let written = answer_with_read_only(
        &rig,
        &roots,
        std::slice::from_ref(&plugins),
        &write_call(&rig.inside, &skill.join("SKILL.md")),
        &[],
    );
    assert!(
        reason(written, "Write").contains(READ_ONLY_FOLDER),
        "a Write into a skill folder asks"
    );
}

/// Oracle: Workstream 2.1 and Row 20, arbitrary outside reads stay blocked:
/// a file outside every root, a secret under home, and a relative climb out
/// of the skill folder after a `cd` each ask naming the outside path. The
/// wrong build resolves the climb against the call's folder, or trusts home.
#[test]
fn a_read_outside_the_skill_folders_still_asks() {
    // Arrange
    let rig = rig();
    let roots = [rig.inside.clone()];
    let (plugins, _) = installed_skill(&rig);
    std::fs::create_dir_all(rig.home.join(".ssh")).expect("ssh folder");
    let reads = [
        (format!("cat {}/secret", rig.outside.display()), "secret"),
        ("cat ~/.ssh/id_rsa".to_owned(), "id_rsa"),
        (
            format!("cd {} && cat ../../../outside/secret", plugins.display()),
            "outside/secret",
        ),
        (
            format!("grep -E 'x$' {}/f", rig.outside.display()),
            "outside/f",
        ),
    ];

    for (command, named) in &reads {
        // Act
        let answered = judged(&rig, &roots, &rig.inside, command);

        // Assert
        let reason = reason(answered, command);
        assert!(
            reason.contains(OUTSIDE_THE_ROOTS) && reason.contains(named),
            "{command}: {reason}"
        );
    }
}

/// Oracle: Workstream 2.2, the fed6c3b6 regression: after `cd <scratch>/cr
/// &&`, `> ../metadata` lies in the scratch root and gets no answer, while
/// `../../outside.txt` from there asks; a `cd` joined by `;` may have failed,
/// so the next command is judged in both folders. The wrong build resolves
/// every relative path in the call's folder.
#[test]
fn a_cd_joined_by_and_moves_the_folder_relative_paths_are_judged_in() {
    // Arrange
    let rig = rig();
    let scratch = rig
        .inside
        .parent()
        .expect("rig root")
        .join("scratch/session-1");
    let checkout = scratch.join("cr-43cb9f7dc");
    std::fs::create_dir_all(&checkout).expect("scratch checkout");
    let roots = [rig.inside.clone(), scratch];
    let cd = format!("cd {}", checkout.display());
    let metadata = format!(
        "{cd} && env -u CC -u CXX cargo metadata --offline --format-version 1 --no-deps > ../metadata-43cb9f7d"
    );
    let climbing = format!("{cd} && echo x > ../../outside.txt");
    let maybe_failed = format!("{cd}; echo x > ../metadata");

    // Act
    let inside_scratch = judged(&rig, &roots, &rig.inside, &metadata);
    let climbed = judged(&rig, &roots, &rig.inside, &climbing);
    let either_folder = judged(&rig, &roots, &rig.inside, &maybe_failed);

    // Assert
    assert_eq!(inside_scratch, Answered::Nothing, "{metadata}");
    let climbed = reason(climbed, &climbing);
    assert!(
        climbed.contains("outside.txt") && climbed.contains(OUTSIDE_THE_ROOTS),
        "{climbed}"
    );
    assert!(
        reason(either_folder, &maybe_failed).contains(OUTSIDE_THE_ROOTS),
        "after `;` the cd may have failed"
    );
}

/// Oracle: Workstream 2.2, a `cd` whose target can't be named for certain
/// asks: `cd -`, `popd`, an option, two operands.
#[test]
fn a_cd_it_cannot_follow_asks() {
    // Arrange
    let rig = rig();
    let roots = [rig.inside.clone()];

    for command in [
        "cd - && cat x",
        "popd && cat x",
        "cd -P sub && cat x",
        "cd a b",
    ] {
        // Act
        let answered = judged(&rig, &roots, &rig.inside, command);

        // Assert
        assert!(reason(answered, command).contains(UNREADABLE), "{command}");
    }
}

/// Oracle: Workstream 2.3, a flat `{a,b}` list expands and each word is
/// judged: inside alternatives get no answer, an outside one asks naming it;
/// a sequence, a nested list, more than 64 words and a list in a redirection
/// can't be read. The wrong build asks for every list, or lets an outside
/// alternative through.
#[test]
fn a_brace_list_expands_and_each_word_is_judged() {
    // Arrange
    let rig = rig();
    let roots = [rig.inside.clone()];
    let many = format!("cat {}", ["{a,b}"; 7].join(""));
    let unreadable = [
        "cp a.txt {1..5}",
        "cat {a,{b,c}}",
        many.as_str(),
        "echo x > {a,b}",
        "cat {a,b",
    ];

    // Act
    let inside = judged(&rig, &roots, &rig.inside, "wc -l src/{a.rs,b.rs,c.rs}");
    let literal = judged(&rig, &roots, &rig.inside, "find . -name x -print {} {x}");
    let outside = judged(&rig, &roots, &rig.inside, "cp a.txt {../outside/b,c}");

    // Assert
    assert_eq!(inside, Answered::Nothing, "inside alternatives");
    assert_eq!(
        literal,
        Answered::Nothing,
        "a list without a comma is literal"
    );
    let outside = reason(outside, "cp a.txt {../outside/b,c}");
    assert!(
        outside.contains("outside/b") && outside.contains(OUTSIDE_THE_ROOTS),
        "{outside}"
    );
    for command in unreadable {
        let answered = judged(&rig, &roots, &rig.inside, command);
        assert!(reason(answered, command).contains(UNREADABLE), "{command}");
    }
}

/// Oracle: Workstream 2.4, an unquoted `#` starting a word comments out the
/// line, `grep`'s `\|` alternation is data in either quoting, and the added
/// read-only programs read only their operands. The wrong build reads the
/// comment's apostrophe as an unterminated quote.
#[test]
fn comments_alternations_and_read_only_programs_read_cleanly() {
    // Arrange
    let rig = rig();
    let roots = [rig.inside.clone()];
    let commands = [
        "# don't fail\ncat file.rs",
        "cat file.rs # it's fine",
        "grep -v \"a\\|b\" src/a.rs",
        "grep -v 'a\\|b' src/a.rs",
        "egrep 'x|y' src/a.rs",
        "tr '/' ':' < notes.md",
        "cmp a.txt b.txt",
        "echo '#'not-a-comment",
    ];

    for command in commands {
        // Act
        let answered = judged(&rig, &roots, &rig.inside, command);

        // Assert
        assert_eq!(answered, Answered::Nothing, "no answer: {command}");
    }
}

/// Oracle: Reviewer F3 on e8ff10184 and Workstream 2.1 ("arbitrary outside
/// reads still ask, through the skill-root exception"): `diff` of two skill
/// folders reads their children by name, and a child link leads outside
/// every root, so it is not read-only and the read-only roots don't cover
/// it; it asks. The wrong build named only the two folders and let it run.
#[test]
fn comparing_two_skill_folders_with_a_child_link_out_asks() {
    // Arrange
    let rig = rig();
    let roots = [rig.inside.clone()];
    let (plugins, _) = installed_skill(&rig);
    let left = plugins.join("cache/left");
    let right = plugins.join("cache/right");
    for folder in [&left, &right] {
        std::fs::create_dir_all(folder).expect("skill folder");
    }
    std::fs::write(rig.outside.join("secret"), "outside").expect("outside file");
    std::os::unix::fs::symlink(rig.outside.join("secret"), left.join("secret"))
        .expect("child link out");
    std::fs::write(right.join("secret"), "inside").expect("inside file");
    let command = format!("diff -r {} {}", left.display(), right.display());

    // Act
    let answered = judged(&rig, &roots, &rig.inside, &command);

    // Assert
    let reason = reason(answered, &command);
    assert!(reason.contains(READ_ONLY_FOLDER), "{reason}");
}

/// Oracle: Workstream 2.3, "total cartesian expansion count <= 64": a list
/// of exactly 64 inside words is read, one of 65 can't be. The wrong build
/// is off by one either way.
#[test]
fn a_brace_expansion_may_make_64_words_and_not_65() {
    // Arrange
    let rig = rig();
    let roots = [rig.inside.clone()];
    let list = |words: usize| {
        let alternatives: Vec<String> = (0..words).map(|word| format!("f{word}")).collect();
        format!("cat src/{{{}}}", alternatives.join(","))
    };

    // Act
    let at_limit = judged(&rig, &roots, &rig.inside, &list(64));
    let over_limit = judged(&rig, &roots, &rig.inside, &list(65));

    // Assert
    assert_eq!(at_limit, Answered::Nothing, "64 words are read");
    let over_limit = reason(over_limit, "65 words");
    assert!(
        over_limit.contains(UNREADABLE) && over_limit.contains("more than 64 words"),
        "{over_limit}"
    );
}

const BRACE_CASES: u64 = 30;
/// Keeps the campaign's reach reproducible across runner profiles.
const BRACE_SEED: u64 = 2_026_121_001;

/// How often the generated lists reached each branch of the property.
#[derive(Default)]
struct BraceReach {
    inside_read: AtomicUsize,
    outside_asked: AtomicUsize,
}

/// Property: a brace list holding one alternative outside the root always
/// asks naming that alternative, wherever it sits in the list and whatever
/// the inside alternatives are; with none outside it gets no answer. The
/// fixed seed's campaign must reach both branches.
#[test]
fn an_outside_brace_alternative_never_slips_through() {
    let reach = BraceReach::default();
    hegel::Hegel::new(|case: hegel::TestCase| check_generated_brace_list(&case, &reach))
        .settings(
            hegel::Settings::new()
                .test_cases(BRACE_CASES)
                .seed(Some(BRACE_SEED)),
        )
        .run();
    for (branch, counter) in [
        ("inside list read", &reach.inside_read),
        ("outside alternative asked", &reach.outside_asked),
    ] {
        let hits = counter.load(Ordering::Relaxed);
        println!("{branch}: {hits} hits (configured {BRACE_CASES}, seed {BRACE_SEED})");
        assert!(hits > 0, "the campaign never reached {branch}");
    }
}

fn check_generated_brace_list(case: &hegel::TestCase, reach: &BraceReach) {
    // Arrange
    let rig = rig();
    let roots = [rig.inside.clone()];
    let count = case.draw(gs::integers::<usize>().min_value(2).max_value(6));
    let mut alternatives: Vec<String> = (0..count)
        .map(|index| format!("in{index}x{}", case.draw(gs::integers::<u16>())))
        .collect();
    let escape = case.draw(gs::booleans());
    let slot = case.draw(gs::integers::<usize>().max_value(count - 1));
    let outside_name = format!("leak{}", case.draw(gs::integers::<u32>()));
    if escape {
        // From src/ in the root, two levels up is the rig's outside folder.
        alternatives[slot] = format!("../../outside/{outside_name}");
    }
    let command = format!("cat src/{{{}}}", alternatives.join(","));

    // Act
    let answered = judged(&rig, &roots, &rig.inside, &command);

    // Assert
    if escape {
        let reason = reason(answered, &command);
        assert!(
            reason.contains(&outside_name) && reason.contains(OUTSIDE_THE_ROOTS),
            "{command}: {reason}"
        );
        reach.outside_asked.fetch_add(1, Ordering::Relaxed);
    } else {
        assert_eq!(answered, Answered::Nothing, "{command}");
        reach.inside_read.fetch_add(1, Ordering::Relaxed);
    }
}
