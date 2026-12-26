use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn private_root() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("router");
    ensure_private_directory(&root).unwrap();
    (dir, root)
}

#[test]
fn a_private_file_has_one_name_no_link_and_mode_0600() {
    let (_dir, root) = private_root();
    let folder = open_private_directory(&root).unwrap();
    assert!(open_private_file(&folder, "login").unwrap().is_none());
    let login = root.join("login");
    std::fs::write(&login, "secret").unwrap();
    set_mode(&login, 0o600);
    assert!(open_private_file(&folder, "login").unwrap().is_some());

    for mode in [0o644, 0o660, 0o700, 0o400] {
        set_mode(&login, mode);
        assert!(open_private_file(&folder, "login").is_err(), "{mode:o}");
    }
    set_mode(&login, 0o600);
    std::fs::hard_link(&login, root.join("second")).unwrap();
    assert!(open_private_file(&folder, "login").is_err(), "two names");
    std::fs::rename(&login, root.join("kept")).unwrap();
    symlink("kept", &login).unwrap();
    assert!(open_private_file(&folder, "login").is_err(), "a link");
    std::fs::remove_file(&login).unwrap();
    std::fs::create_dir(&login).unwrap();
    assert!(open_private_file(&folder, "login").is_err(), "a folder");
}

#[test]
fn a_grouping_folder_may_have_any_mode_and_a_private_one_only_0700() {
    let (_dir, root) = private_root();
    let router = open_router_directory(&root).unwrap();
    assert!(open_grouping_child(&router, "accounts", MissingFolder::Refuse).is_err());
    assert!(!root.join("accounts").exists(), "refusing creates nothing");
    let created = open_grouping_child(&router, "accounts", MissingFolder::Create).unwrap();
    assert_eq!(created.metadata().unwrap().mode() & 0o7777, 0o700);
    for mode in [0o755, 0o750, 0o500, 0o2700] {
        set_mode(&root.join("accounts"), mode);
        open_grouping_child(&router, "accounts", MissingFolder::Create).unwrap();
        open_owned_directory(&root.join("accounts")).unwrap();
        assert!(
            open_private_child(&router, "accounts", MissingFolder::Create).is_err(),
            "{mode:o}"
        );
        assert!(open_private_directory(&root.join("accounts")).is_err());
    }
}

#[test]
fn a_folder_replaced_by_a_link_is_refused_and_nothing_is_created_behind_it() {
    let (dir, root) = private_root();
    let elsewhere = dir.path().join("elsewhere");
    ensure_private_directory(&elsewhere).unwrap();
    symlink(&elsewhere, root.join("accounts")).unwrap();
    let router = open_router_directory(&root).unwrap();
    assert!(open_grouping_child(&router, "accounts", MissingFolder::Create).is_err());
    assert!(open_private_child(&router, "accounts", MissingFolder::Create).is_err());
    assert!(open_owned_directory(&root.join("accounts")).is_err());
    assert!(open_private_child(&router, "../elsewhere", MissingFolder::Create).is_err());
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
}

#[test]
fn the_router_folder_is_refused_when_others_can_write_it() {
    let (_dir, root) = private_root();
    for (mode, accepted) in [(0o755, true), (0o700, true), (0o770, false), (0o702, false)] {
        set_mode(&root, mode);
        assert_eq!(open_router_directory(&root).is_ok(), accepted, "{mode:o}");
    }
    set_mode(&root, 0o700);
}
