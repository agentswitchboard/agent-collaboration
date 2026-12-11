//! The agents' skill folders are readable and never writable (tmp/acp-fix-plan.md
//! Workstream 3), and a read-only command line is read for the paths it names.

use super::InFolderGrant;
use super::tests::{Folders, NO_TITLES, file_call, folders, options, shell_call};
use agent_client_protocol::schema::v1::ToolKind;
use session_event_model::PermissionDenialReason;
use std::path::PathBuf;

/// A grant over the project and scratch folders with `plugins` as its one
/// read-only root, and a skill file inside it.
fn grant_with_skill_folder(folders: &Folders) -> (InFolderGrant, PathBuf, PathBuf) {
    let plugins = folders.root.join("home/.claude/plugins");
    let skills = plugins.join("cache/sunstack/skills");
    std::fs::create_dir_all(skills.join("role-implementer")).expect("skill folder");
    std::fs::write(skills.join("role-implementer/SKILL.md"), "skill").expect("skill file");
    let grant = InFolderGrant::new(&folders.project, &folders.scratch, &[])
        .expect("grant")
        .with_read_only_roots(std::slice::from_ref(&plugins));
    (grant, plugins, skills)
}

/// Oracle: Workstream 3.4, Sidekick a743a460's first turn: `cd <skills> &&
/// cat <rel>/SKILL.md &` is allowed once when the plugins folder is a
/// read-only root. The wrong build refuses it `unreadableCommandOrTarget`
/// with no paths.
#[test]
fn reading_an_installed_skill_through_a_cd_chain_is_allowed_once() {
    // Arrange
    let folders = folders();
    let (grant, _, skills) = grant_with_skill_folder(&folders);
    let command = format!("cd {} && cat role-implementer/SKILL.md &", skills.display());

    // Act
    let answered = grant.allow_once(&shell_call(&command), &options(), &NO_TITLES);

    // Assert
    assert_eq!(answered.expect("allowed once").0.as_ref(), "allow");
}

/// Oracle: Workstream 3.4, a read of a skill file is allowed once, while an
/// edit, a delete, a move or a file utility that changes it is refused
/// `pathOutsideWorkRoots`. The wrong build lets the read-only roots cover
/// every scope.
#[test]
fn a_read_only_root_allows_reads_and_refuses_every_write() {
    // Arrange
    let folders = folders();
    let (grant, _, skills) = grant_with_skill_folder(&folders);
    let skill = skills.join("role-implementer/SKILL.md");
    let reads = [
        ("read", file_call(ToolKind::Read, &[&skill])),
        ("search", file_call(ToolKind::Search, &[&skills])),
        ("cat", shell_call(&format!("cat {}", skill.display()))),
        (
            "grep",
            shell_call(&format!("grep -rn needle {}", skills.display())),
        ),
    ];
    let writes = [
        ("edit", file_call(ToolKind::Edit, &[&skill])),
        ("delete", file_call(ToolKind::Delete, &[&skill])),
        ("move", file_call(ToolKind::Move, &[&skill])),
        ("rm", shell_call(&format!("rm {}", skill.display()))),
        (
            "touch",
            shell_call(&format!("touch {}/new", skills.display())),
        ),
    ];

    for (case, call) in reads {
        // Act
        let answered = grant.allow_once(&call, &options(), &NO_TITLES);

        // Assert
        assert!(answered.is_ok(), "{case} is allowed once: {answered:?}");
    }
    for (case, call) in writes {
        // Act
        let denial = grant
            .allow_once(&call, &options(), &NO_TITLES)
            .expect_err(case);

        // Assert
        assert_eq!(
            denial.reason(),
            PermissionDenialReason::PathOutsideWorkRoots,
            "{case}"
        );
    }
}

/// Oracle: Workstream 3.4, `cat /outside/secret` is refused
/// `pathOutsideWorkRoots` naming that path, and the read-only roots never
/// reach past their own folders. The wrong build allows any read.
#[test]
fn a_read_outside_every_folder_names_the_outside_path() {
    // Arrange
    let folders = folders();
    let (grant, plugins, _) = grant_with_skill_folder(&folders);
    let secret = folders.root.join("outside/secret");
    let beside_plugins = plugins.with_file_name("settings.json");

    for outside in [&secret, &beside_plugins] {
        // Act
        let denial = grant
            .allow_once(
                &shell_call(&format!("cat {}", outside.display())),
                &options(),
                &NO_TITLES,
            )
            .expect_err("outside");

        // Assert
        assert_eq!(
            denial.reason(),
            PermissionDenialReason::PathOutsideWorkRoots
        );
        assert_eq!(denial.paths(), [outside.display().to_string()].as_slice());
    }
}

/// Oracle: Workstream 3.4, command substitution, a redirection into a
/// read-only root and a `$` expansion stay `unreadableCommandOrTarget`.
#[test]
fn shell_syntax_around_a_read_stays_unreadable() {
    // Arrange
    let folders = folders();
    let (grant, plugins, skills) = grant_with_skill_folder(&folders);
    let commands = [
        format!("cat $(pwd)/{}", skills.display()),
        format!(
            "cat {}/a > {}/x",
            folders.scratch.display(),
            plugins.display()
        ),
        format!("cat $HOME/{}", skills.display()),
    ];

    for command in commands {
        // Act
        let denial = grant
            .allow_once(&shell_call(&command), &options(), &NO_TITLES)
            .expect_err(&command);

        // Assert
        assert_eq!(
            denial.reason(),
            PermissionDenialReason::UnreadableCommandOrTarget,
            "{command}"
        );
    }
}

/// Oracle: Workstream 3.2, a read-only command may read the working folder,
/// while a file utility that changes files keeps the scratch-and-work-roots
/// rule. The wrong build either refuses the read or lets `rm` act in the
/// project.
#[test]
fn the_working_folder_is_readable_by_a_read_only_line_but_not_changed_by_a_utility() {
    // Arrange
    let folders = folders();
    let grant = InFolderGrant::new(&folders.project, &folders.scratch, &[]).expect("grant");
    let project_file = folders.project.join("src/lib.rs");

    // Act
    let read = grant.allow_once(
        &shell_call(&format!("head -n 5 {}", project_file.display())),
        &options(),
        &NO_TITLES,
    );
    let removed = grant.allow_once(
        &shell_call(&format!("rm {}", project_file.display())),
        &options(),
        &NO_TITLES,
    );

    // Assert
    assert!(read.is_ok(), "{read:?}");
    assert_eq!(
        removed.expect_err("rm in the project asks").reason(),
        PermissionDenialReason::PathOutsideWorkRoots
    );
}

/// Oracle: Reviewer F1 on e8ff10184: `rg --files <dir>` lists `<dir>`, so
/// after `cd <allowed>` a folder outside every root is refused naming it,
/// and a folder inside is allowed once. The wrong build listed the outside
/// folder under the `cd` folder's approval.
#[test]
fn rg_files_after_a_cd_is_judged_by_the_folder_it_lists() {
    // Arrange
    let folders = folders();
    let (grant, _, skills) = grant_with_skill_folder(&folders);
    let outside = folders.root.join("outside");
    let listing = |folder: &std::path::Path| {
        shell_call(&format!(
            "cd {} && rg --files {}",
            skills.display(),
            folder.display()
        ))
    };

    // Act
    let refused = grant.allow_once(&listing(&outside), &options(), &NO_TITLES);
    let allowed = grant.allow_once(
        &listing(&skills.join("role-implementer")),
        &options(),
        &NO_TITLES,
    );

    // Assert
    let denial = refused.expect_err("an outside listing asks");
    assert_eq!(
        denial.reason(),
        PermissionDenialReason::PathOutsideWorkRoots
    );
    assert_eq!(denial.paths(), [outside.display().to_string()].as_slice());
    assert_eq!(allowed.expect("an inside listing").0.as_ref(), "allow");
}

/// Oracle: Reviewer F2 on e8ff10184: after an allowed absolute `cd`, a
/// relative `cd` or `cd -` may land outside (through `CDPATH` or `OLDPWD`),
/// so the request is unreadable; an absolute second `cd` into the folder is
/// allowed once. The wrong build approved the guessed in-root landing.
#[test]
fn a_second_cd_is_allowed_only_to_an_absolute_folder() {
    // Arrange
    let folders = folders();
    let (grant, _, skills) = grant_with_skill_folder(&folders);
    let skill = skills.join("role-implementer");
    let first = skills.display();

    for command in [
        format!("cd {first} && cd role-implementer && cat SKILL.md"),
        format!("cd {first} && cd - && cat SKILL.md"),
    ] {
        // Act
        let denial = grant
            .allow_once(&shell_call(&command), &options(), &NO_TITLES)
            .expect_err(&command);

        // Assert
        assert_eq!(
            denial.reason(),
            PermissionDenialReason::UnreadableCommandOrTarget,
            "{command}"
        );
    }
    let absolute = format!("cd {first} && cd {} && cat SKILL.md", skill.display());
    assert_eq!(
        grant
            .allow_once(&shell_call(&absolute), &options(), &NO_TITLES)
            .expect(&absolute)
            .0
            .as_ref(),
        "allow"
    );
}
