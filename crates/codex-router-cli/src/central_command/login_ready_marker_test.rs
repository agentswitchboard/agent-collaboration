use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use log_capture_test_support::CapturedLog;
use router_clock::ManualClock;
use tempfile::TempDir;
use uuid::Uuid;

use super::*;

/// A private Router root with a broker directory of this mode.
fn router_root(broker_mode: u32) -> TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let broker = root.path().join("broker");
    fs::create_dir(&broker).unwrap();
    fs::set_permissions(broker, fs::Permissions::from_mode(broker_mode)).unwrap();
    root
}

fn marker_in(root: &Path) -> PathBuf {
    root.join("broker/person-login-ready")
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
