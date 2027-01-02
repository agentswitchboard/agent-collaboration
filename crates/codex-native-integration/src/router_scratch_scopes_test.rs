use super::*;
use std::time::Duration;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[test]
fn preparing_a_scope_creates_a_short_private_temp_directory_and_rejects_aliases() {
    let root = scratch_root();
    let scratch = root.path().join("scratch/abc");
    let temp = root.path().join("t/ddaf35a19361");
    prepare_scratch_scope(&scratch).unwrap();
    let metadata = std::fs::symlink_metadata(&temp).unwrap();
    assert!(metadata.is_dir());
    assert_eq!(metadata.permissions().mode() & 0o7777, 0o700);

    let elsewhere = root.path().join("elsewhere");
    std::fs::rename(&temp, &elsewhere).unwrap();
    std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &temp).unwrap();
    assert!(prepare_scratch_scope(&scratch).is_err());
    assert!(prepare_session_temp(&scratch).is_err());
    assert!(scope_pair_last_change(&scratch).is_err());
    assert_eq!(elsewhere.metadata().unwrap().mode() & 0o7777, 0o755);
}

#[test]
fn temp_ownership_check_rejects_a_different_uid_even_for_a_private_directory() {
    let root = scratch_root();
    let folder = root.path().join("private");
    ensure_private_directory(&folder).unwrap();
    let uid = crate::current_effective_uid();
    assert!(owned_temp_metadata(&folder, uid).is_ok());
    assert!(owned_temp_metadata(&folder, uid.wrapping_add(1)).is_err());
}

#[test]
fn resume_repairs_exposed_temp_permissions_but_preserves_private_modes() {
    let root = scratch_root();
    let scratch = root.path().join("scratch/abc");
    let temp = root.path().join("t/ddaf35a19361");
    prepare_scratch_scope(&scratch).unwrap();
    for (mode, expected) in [(0o755, 0o700), (0o500, 0o500)] {
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(mode)).unwrap();
        prepare_session_temp(&scratch).unwrap();
        assert_eq!(temp.symlink_metadata().unwrap().mode() & 0o7777, expected);
    }
}

#[test]
fn widened_temp_permissions_do_not_block_sweep_or_paired_rename() {
    let root = scratch_root();
    let parent = root.path().join("scratch");
    let scratch = parent.join("abc");
    let temp = root.path().join("t/ddaf35a19361");
    prepare_scratch_scope(&scratch).unwrap();
    std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755)).unwrap();

    let lock = try_lock_scratch_scope_exclusively(&parent, "abc")
        .unwrap()
        .unwrap();
    assert!(scope_pair_last_change(&scratch).unwrap() >= modified(&temp));
    let hidden = parent.join(".removing-abc");
    let detached = rename_scope_pair(&lock, &scratch, &hidden)
        .unwrap()
        .unwrap();
    assert!(hidden.is_dir() && detached.is_dir());
    assert!(!scratch.try_exists().unwrap() && !temp.try_exists().unwrap());
}

fn populate_read_only_temp(folder: &Path) {
    let nested = folder.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("file"), b"contents").unwrap();
    for path in [nested.as_path(), folder] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o500)).unwrap();
    }
}

#[test]
fn paired_removal_reclaims_read_only_temp_with_nested_files() {
    let root = scratch_root();
    let parent = root.path().join("scratch");
    let scratch = parent.join("abc");
    prepare_scratch_scope(&scratch).unwrap();
    let temp = session_temp_dir_for_scratch(&scratch).unwrap();
    populate_read_only_temp(&temp);
    let lock = try_lock_scratch_scope_exclusively(&parent, "abc")
        .unwrap()
        .unwrap();
    let hidden = parent.join(".removing-abc");
    remove_scope_pair(lock, &scratch, &hidden, |err| {
        panic!("temp removal failed: {err}")
    })
    .unwrap();
    for path in [
        scratch,
        hidden,
        temp.clone(),
        temp.with_file_name(".removing-abc"),
    ] {
        assert!(!path.try_exists().unwrap());
    }
}

#[test]
fn detached_removal_reclaims_multiple_read_only_trees_without_following_links() {
    let root = scratch_root();
    let parent = root.path().join("scratch");
    prepare_scratch_scope(&parent.join("abc")).unwrap();
    let outside = root.path().join("outside");
    populate_read_only_temp(&outside);
    let trees = ["a", "b"].map(|name| root.path().join(format!("t/.removing-{name}")));
    for tree in &trees {
        std::fs::create_dir(tree).unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("link")).unwrap();
        populate_read_only_temp(tree);
    }
    remove_detached_temp(&parent).unwrap();
    for tree in trees {
        assert!(!tree.try_exists().unwrap());
    }
    assert_eq!(outside.metadata().unwrap().mode() & 0o777, 0o500);
    assert!(outside.join("nested/file").is_file());
    for path in [outside.clone(), outside.join("nested")] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

fn scratch_root() -> tempfile::TempDir {
    tempfile::tempdir().expect("scratch root")
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .expect("modification time")
}

fn age(path: &Path, at: SystemTime) {
    File::open(path)
        .and_then(|file| file.set_modified(at))
        .expect("age fixture");
}

#[test]
fn preparing_a_scope_creates_a_private_folder_and_records_its_use() {
    let root = scratch_root();
    let folder = root.path().join("session-a");

    prepare_scratch_scope(&folder).expect("prepare");

    let mode = std::fs::metadata(&folder)
        .expect("folder")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    assert!(folder.join(SCRATCH_LAST_USED_FILE_NAME).is_file());
}

#[test]
fn preparing_an_existing_scope_records_a_new_use_and_keeps_its_contents() {
    let root = scratch_root();
    let folder = root.path().join("thread-root");
    prepare_scratch_scope(&folder).expect("first use");
    std::fs::write(folder.join("notes.md"), b"kept").expect("content");
    let marker = folder.join(SCRATCH_LAST_USED_FILE_NAME);
    let old = SystemTime::now() - 40 * DAY;
    age(&marker, old);

    prepare_scratch_scope(&folder).expect("second use");

    assert!(
        modified(&marker) > old + 39 * DAY,
        "the use stamp moved to now"
    );
    assert_eq!(
        std::fs::read(folder.join("notes.md")).expect("kept"),
        b"kept"
    );
}

#[test]
fn an_exclusive_hold_excludes_another_exclusive_and_a_shared_hold_excludes_the_sweep() {
    let root = scratch_root();
    let held = try_lock_scratch_scope_exclusively(root.path(), "scope")
        .expect("lock")
        .expect("first exclusive hold");

    let second = try_lock_scratch_scope_exclusively(root.path(), "scope").expect("lock");
    assert!(
        second.is_none(),
        "a second exclusive hold must not be granted"
    );
    drop(held);

    let creator = open_scope_lock(root.path(), "scope").expect("creator lock");
    creator.lock_shared().expect("creator shared hold");
    let sweep = try_lock_scratch_scope_exclusively(root.path(), "scope").expect("lock");
    assert!(
        sweep.is_none(),
        "the sweep must skip a scope a creator holds"
    );
    drop(creator);
    assert!(
        try_lock_scratch_scope_exclusively(root.path(), "scope")
            .expect("lock")
            .is_some()
    );
}

#[test]
fn the_last_change_is_the_newest_modification_anywhere_in_the_folder() {
    let root = scratch_root();
    let folder = root.path().join("scope");
    std::fs::create_dir_all(folder.join("nested/deeper")).expect("tree");
    let file = folder.join("nested/deeper/recent.txt");
    std::fs::write(&file, b"x").expect("file");
    let old = SystemTime::now() - 40 * DAY;
    let recent = SystemTime::now() - 2 * DAY;
    for path in [
        folder.clone(),
        folder.join("nested"),
        folder.join("nested/deeper"),
    ] {
        age(&path, old);
    }
    age(&file, recent);

    assert_eq!(
        scratch_scope_last_change(&folder).expect("last change"),
        recent
    );
}

#[test]
fn an_unreadable_entry_makes_the_last_change_unknown() {
    let root = scratch_root();
    let folder = root.path().join("scope");
    let locked = folder.join("locked");
    std::fs::create_dir_all(locked.join("inside")).expect("tree");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("unreadable");

    let result = scratch_scope_last_change(&folder);

    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700))
        .expect("restore for cleanup");
    assert!(result.is_err(), "unknown use must not read as old");
}
