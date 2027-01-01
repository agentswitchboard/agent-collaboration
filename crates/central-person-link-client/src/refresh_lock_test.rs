use router_clock::ClockNow as _;
use std::{
    fs::TryLockError,
    io::{BufRead, BufReader, Read},
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use router_clock::ManualClock;

use super::*;

const CHILD_PATH_VARIABLE: &str = "REFRESH_LOCK_CHILD_PATH";
const CHILD_HOLDS_LOCK: &str = "refresh-lock-held";

fn manual_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp(1_900_000_000, 0).unwrap(),
    ))
}

fn far_deadline(clock: &ManualClock) -> ClockInstant {
    clock.monotonic_now().after(Duration::from_secs(3_600))
}

fn assert_held_elsewhere(path: &Path) {
    let probe = open_lock_file(path).unwrap();
    assert!(matches!(probe.try_lock(), Err(TryLockError::WouldBlock)));
}

#[test]
fn separately_opened_lock_files_on_one_path_in_one_process_exclude_each_other() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("central-login.lock");
    let first = open_and_lock(&path).unwrap();

    assert_held_elsewhere(&path);

    drop(first);
    let second = open_lock_file(&path).unwrap();
    assert!(second.try_lock().is_ok());
}

#[tokio::test]
async fn acquiring_creates_an_owner_only_directory_and_an_empty_owner_only_file() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("router-state");
    let path = parent.join("central-login.lock");
    let clock = manual_clock();

    let guard = acquire_refresh_lock(&path, clock.as_ref(), far_deadline(&clock))
        .await
        .unwrap();

    assert_eq!(
        parent.metadata().unwrap().permissions().mode() & 0o777,
        0o700
    );
    let file = path.metadata().unwrap();
    assert_eq!(file.permissions().mode() & 0o777, 0o600);
    assert_eq!(file.len(), 0);
    assert_held_elsewhere(&path);
    drop(guard);
    assert!(open_lock_file(&path).unwrap().try_lock().is_ok());
}

#[tokio::test]
async fn a_reached_deadline_ends_the_wait_without_taking_the_lock() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("central-login.lock");
    let holder = open_and_lock(&path).unwrap();
    let clock = manual_clock();
    let deadline = clock.monotonic_now().after(Duration::from_secs(1));

    let (waited, ()) = tokio::join!(
        acquire_refresh_lock(&path, clock.as_ref(), deadline),
        async {
            clock.advance(Duration::from_secs(1)).unwrap();
        }
    );

    assert!(matches!(waited, Err(PersonLinkError::Deadline)));
    assert_held_elsewhere(&path);
    drop(holder);
}

#[tokio::test]
async fn a_lock_held_by_another_process_is_waited_for_and_released_when_it_dies() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("central-login.lock");
    let selector = format!(
        "{}::refresh_lock_holder_child",
        module_path!().split_once("::").unwrap().1
    );
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &selector, "--ignored", "--nocapture"])
        .env(CHILD_PATH_VARIABLE, &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    // libtest may print `test <name> ... ` on the same line before the child's own output.
    let held = lines.any(|line| line.unwrap().ends_with(CHILD_HOLDS_LOCK));
    assert!(
        held,
        "child `{selector}` matched no test or exited before taking the lock"
    );
    let clock = manual_clock();
    let deadline = far_deadline(&clock);
    let waiting_path = path.clone();
    let waiting_clock = clock.clone();
    let waiting = tokio::spawn(async move {
        acquire_refresh_lock(&waiting_path, waiting_clock.as_ref(), deadline)
            .await
            .map(|_guard| ())
    });

    // The acquire's deadline wait is polled only after its `flock` task was polled
    // and found unfinished, so this check is the waiter observed blocked.
    clock.not_due_check_now(deadline).await;
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    assert!(
        !waiting.is_finished(),
        "acquire returned while another process held the lock"
    );
    assert_held_elsewhere(&path);
    child.kill().unwrap();
    child.wait().unwrap();

    assert!(waiting.await.unwrap().is_ok());
}

#[test]
#[ignore = "lock holder child, started only by its parent test"]
fn refresh_lock_holder_child() {
    let path = std::env::var_os(CHILD_PATH_VARIABLE).expect("run only by the parent test");
    let _held = open_and_lock(Path::new(&path)).unwrap();
    println!("{CHILD_HOLDS_LOCK}");
    // Hold until the parent kills this process; stdin stays open until then.
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
}
