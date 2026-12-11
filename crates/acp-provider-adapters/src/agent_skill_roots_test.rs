use super::agent_skill_read_only_roots;
use std::path::Path;

/// Oracle: tmp/acp-fix-plan.md Workstream 3.1, the trusted read-only roots
/// are the existing skill/plugin folders under home, canonicalized, absent
/// ones skipped. The wrong build returns absent folders (which a grant would
/// then trust if later created by anything) or a folder outside home.
#[test]
fn only_existing_skill_folders_under_home_are_named() {
    // Arrange
    let home = tempfile::tempdir().expect("home");
    let home_path = std::fs::canonicalize(home.path()).expect("canonical home");
    std::fs::create_dir_all(home_path.join(".claude/plugins/cache")).expect("plugins");
    std::fs::create_dir_all(home_path.join(".agents/skills")).expect("agent skills");
    std::fs::create_dir_all(home_path.join(".gemini/config")).expect("gemini config");
    std::fs::write(
        home_path.join(".gemini/config/skills"),
        "a file, not a folder",
    )
    .expect("file named like a skill folder");

    // Act
    let roots = agent_skill_read_only_roots(&home_path);

    // Assert
    assert_eq!(
        roots,
        vec![
            home_path.join(".claude/plugins"),
            home_path.join(".agents/skills")
        ]
    );
}

/// Oracle: an unknown home must never become the filesystem root; the wrong
/// build joins the folders onto `""` and trusts relative paths.
#[test]
fn an_empty_or_relative_home_names_no_folder() {
    assert!(agent_skill_read_only_roots(Path::new("")).is_empty());
    assert!(agent_skill_read_only_roots(Path::new("relative/home")).is_empty());
}
