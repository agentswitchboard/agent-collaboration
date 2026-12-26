use super::*;
use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn an_empty_private_folder_that_leaves_nothing_behind_and_follows_no_link() {
    let root = tempfile::tempdir().unwrap();
    let kept = root.path().join("kept");
    fs::create_dir(&kept).unwrap();
    fs::write(kept.join("file"), "kept").unwrap();
    let leftover = root.path().join("capability-home-claude");
    fs::create_dir(&leftover).unwrap();
    std::os::unix::fs::symlink(&kept, leftover.join("link")).unwrap();

    let home = CapabilityHome::create(root.path(), "claude").unwrap();
    assert_eq!(home.path(), leftover);
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
    let mode = fs::metadata(home.path()).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o700);
    fs::write(home.path().join("written"), "by the program").unwrap();
    drop(home);
    assert!(!leftover.exists());

    std::os::unix::fs::symlink(&kept, &leftover).unwrap();
    drop(CapabilityHome::create(root.path(), "claude").unwrap());
    assert_eq!(fs::read_to_string(kept.join("file")).unwrap(), "kept");
}
