use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

use log_capture_test_support::CapturedLog;
use router_clock::ManualClock;
use tempfile::TempDir;
use uuid::Uuid;

use super::*;

fn generation(n: u128) -> Uuid {
    Uuid::from_u128(0x019a_3dce_2000_7000_8000_0000_0000_0000 + n)
}

fn allow(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// A private Router root without a broker directory.
fn router_root_before_its_first_run() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    allow(root.path(), 0o700);
    root
}

/// A private Router root with a broker directory of this mode.
fn router_root(broker_mode: u32) -> TempDir {
    let root = router_root_before_its_first_run();
    let broker = root.path().join("broker");
    fs::create_dir(&broker).unwrap();
    allow(&broker, broker_mode);
    root
}

fn marker_in(root: &Path) -> PathBuf {
    root.join("broker/person-login-ready")
}

fn names_in(directory: &Path) -> Vec<String> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[test]
fn each_login_replaces_the_marker_with_its_own_private_generation() {
    let root = router_root(0o700);
    let marker = marker_in(root.path());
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
        assert_eq!(names_in(marker.parent().unwrap()), ["person-login-ready"]);
    }
}

#[test]
fn a_marker_that_is_a_symlink_is_replaced_and_its_target_is_left_alone() {
    let root = router_root(0o700);
    let marker = marker_in(root.path());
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
    let root = router_root_before_its_first_run();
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
    let shared_root = router_root(0o700);
    allow(shared_root.path(), 0o755);

    let shared_broker = router_root(0o755);

    let linked_broker = router_root_before_its_first_run();
    let target = router_root_before_its_first_run();
    symlink(target.path(), linked_broker.path().join("broker")).unwrap();

    let file_broker = router_root_before_its_first_run();
    fs::write(file_broker.path().join("broker"), "").unwrap();

    let unreadable_broker = router_root(0o000);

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
    let root = router_root(0o700);
    let marker = marker_in(root.path());
    fs::create_dir(&marker).unwrap();

    assert_eq!(
        write_person_login_ready(root.path(), generation(1)),
        LoginReadyMarkerOutcome::IoError
    );
    assert_eq!(names_in(marker.parent().unwrap()), ["person-login-ready"]);
}

#[test]
fn each_way_the_marker_can_end_logs_its_own_closed_outcome() {
    const MILLIS: u64 = 1_900_000_000_123;
    let log = CapturedLog::install_for_process();
    let clock = ManualClock::new(
        chrono::DateTime::from_timestamp_millis(i64::try_from(MILLIS).unwrap()).unwrap(),
    );
    let ready = router_root(0o700);
    let shared = router_root(0o755);
    let occupied = router_root(0o700);
    fs::create_dir(marker_in(occupied.path())).unwrap();
    let never_ran = tempfile::tempdir().unwrap();

    announce_saved_login(Some(ready.path()), &clock);
    announce_saved_login(Some(&never_ran.path().join("router")), &clock);
    announce_saved_login(None, &clock);
    announce_saved_login(Some(shared.path()), &clock);
    announce_saved_login(Some(occupied.path()), &clock);

    let generation: Uuid = fs::read_to_string(marker_in(ready.path()))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(generation.get_version_num(), 7);
    let (seconds, nanos) = generation.get_timestamp().unwrap().to_unix();
    assert_eq!(
        seconds * 1_000 + u64::from(nanos / 1_000_000),
        MILLIS,
        "the generation is not from the injected clock"
    );
    assert!(!marker_in(shared.path()).exists());
    assert_eq!(
        log.steps(),
        [
            "write_login_ready_marker marker_action=written",
            "write_login_ready_marker marker_action=skipped_missing_broker_dir",
            "write_login_ready_marker marker_action=skipped_missing_broker_dir",
            "write_login_ready_marker failure_kind=unsafe_dir marker_action=refused_unsafe_dir",
            "write_login_ready_marker failure_kind=io_error marker_action=io_error",
        ]
    );
    log.assert_free_of(&[("the marker's generation", &generation.to_string())]);
}

#[test]
fn two_logins_in_the_same_millisecond_leave_different_generations() {
    let root = router_root(0o700);
    let clock = ManualClock::new(chrono::DateTime::UNIX_EPOCH);
    announce_saved_login(Some(root.path()), &clock);
    let first = fs::read_to_string(marker_in(root.path())).unwrap();
    announce_saved_login(Some(root.path()), &clock);
    assert_ne!(fs::read_to_string(marker_in(root.path())).unwrap(), first);
}
