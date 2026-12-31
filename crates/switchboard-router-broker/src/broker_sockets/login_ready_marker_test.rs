use super::*;
use crate::broker_sockets::BrokerSocketPaths;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};
use tempfile::TempDir;

fn generation(n: u128) -> Uuid {
    Uuid::from_u128(0x019a_3dce_2000_7000_8000_0000_0000_0000 + n)
}

fn allow(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// A private Router root without a broker directory.
fn router_root() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    allow(root.path(), 0o700);
    root
}

fn names_in(directory: &Path) -> Vec<String> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[test]
fn each_login_replaces_the_marker_with_its_own_private_generation() {
    let root = router_root();
    let paths = BrokerSocketPaths::for_router_root(root.path()).unwrap();
    let marker = paths.person_login_ready();
    assert_eq!(marker.file_name().unwrap(), "person-login-ready");
    for (login, text) in [
        (generation(1), "019a3dce-2000-7000-8000-000000000001"),
        (generation(2), "019a3dce-2000-7000-8000-000000000002"),
    ] {
        assert_eq!(
            write_person_login_ready(root.path(), login),
            LoginReadyMarkerOutcome::Written
        );
        assert_eq!(fs::read_to_string(&marker).unwrap(), text);
        let mode = fs::metadata(&marker).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // Nothing unfinished stays beside it.
        assert_eq!(
            names_in(marker.parent().unwrap()),
            [PERSON_LOGIN_READY_FILENAME]
        );
    }
}

#[test]
fn a_marker_that_is_a_symlink_is_replaced_and_its_target_is_left_alone() {
    let root = router_root();
    let marker = BrokerSocketPaths::for_router_root(root.path())
        .unwrap()
        .person_login_ready();
    let elsewhere = root.path().join("elsewhere");
    fs::write(&elsewhere, "keep").unwrap();
    symlink(&elsewhere, &marker).unwrap();

    assert_eq!(
        write_person_login_ready(root.path(), generation(1)),
        LoginReadyMarkerOutcome::Written
    );
    assert_eq!(fs::read_to_string(elsewhere).unwrap(), "keep");
    assert!(fs::symlink_metadata(marker).unwrap().is_file());
}

#[test]
fn a_router_that_never_ran_is_skipped_without_creating_its_directory() {
    let root = router_root();
    for missing in [root.path().to_owned(), root.path().join("never/created")] {
        assert_eq!(
            write_person_login_ready(&missing, generation(1)),
            LoginReadyMarkerOutcome::SkippedMissingBrokerDir
        );
    }
    assert!(names_in(root.path()).is_empty());
}

#[test]
fn a_directory_that_others_could_control_is_refused_and_not_written_to() {
    let shared_root = router_root();
    fs::create_dir(shared_root.path().join("broker")).unwrap();
    allow(&shared_root.path().join("broker"), 0o700);
    allow(shared_root.path(), 0o755);

    let shared_broker = router_root();
    fs::create_dir(shared_broker.path().join("broker")).unwrap();
    allow(&shared_broker.path().join("broker"), 0o755);

    let linked_broker = router_root();
    let target = router_root();
    symlink(target.path(), linked_broker.path().join("broker")).unwrap();

    let file_broker = router_root();
    fs::write(file_broker.path().join("broker"), "").unwrap();

    let unreadable_broker = router_root();
    fs::create_dir(unreadable_broker.path().join("broker")).unwrap();
    allow(&unreadable_broker.path().join("broker"), 0o000);

    for (case, root) in [
        ("a root others can read", &shared_root),
        ("a broker directory others can read", &shared_broker),
        ("a symlinked broker directory", &linked_broker),
        ("a file in the directory's place", &file_broker),
        (
            "a broker directory that cannot be opened",
            &unreadable_broker,
        ),
    ] {
        assert_eq!(
            write_person_login_ready(root.path(), generation(1)),
            LoginReadyMarkerOutcome::RefusedUnsafeDir,
            "{case}"
        );
    }
    assert_eq!(
        write_person_login_ready(Path::new("relative/router"), generation(1)),
        LoginReadyMarkerOutcome::RefusedUnsafeDir
    );
    assert!(names_in(&shared_root.path().join("broker")).is_empty());
    assert!(names_in(&shared_broker.path().join("broker")).is_empty());
    assert!(names_in(target.path()).is_empty());
}

#[test]
fn a_marker_that_cannot_be_replaced_is_an_io_error_and_leaves_nothing_behind() {
    let root = router_root();
    let marker = BrokerSocketPaths::for_router_root(root.path())
        .unwrap()
        .person_login_ready();
    fs::create_dir(&marker).unwrap();

    assert_eq!(
        write_person_login_ready(root.path(), generation(1)),
        LoginReadyMarkerOutcome::IoError
    );
    assert_eq!(
        names_in(marker.parent().unwrap()),
        [PERSON_LOGIN_READY_FILENAME]
    );
}
