use super::existing_folders_once;
use std::path::PathBuf;

/// Oracle: design 2.3 with Verifier finding 2, inspect names the folders the
/// in-folder grant and the agent actually use: a root missing on this
/// computer and a root that is a file are left out, a symlink and the folder
/// it names are reported once, canonical, and order is kept. The wrong build
/// lists the configured strings as written.
#[test]
fn inspect_reports_existing_folders_canonical_and_once() {
    // Arrange
    let staging = tempfile::tempdir().expect("staging folder");
    let base = std::fs::canonicalize(staging.path()).expect("canonical staging");
    let project = base.join("project");
    let root = base.join("root");
    std::fs::create_dir_all(&project).expect("project");
    std::fs::create_dir_all(&root).expect("root");
    let alias = base.join("root-alias");
    std::os::unix::fs::symlink(&root, &alias).expect("root alias");
    let file = base.join("not-a-folder");
    std::fs::write(&file, "file").expect("file root");
    let missing = base.join("missing");
    let through_alias: PathBuf = staging.path().join("root-alias");

    // Act
    let reported = existing_folders_once(
        [
            project.clone(),
            missing,
            through_alias,
            file,
            root.clone(),
            alias,
            project.join("tmp"),
        ]
        .into_iter(),
    );

    // Assert
    assert_eq!(
        reported,
        [project.display().to_string(), root.display().to_string()]
    );
}
