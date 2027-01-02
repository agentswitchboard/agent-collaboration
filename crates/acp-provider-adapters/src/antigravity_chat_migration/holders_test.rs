use super::*;
use router_clock::ManualClock;
use std::{fs, process::Stdio};

#[tokio::test]
async fn sqlite_sidecars_vanish_between_inventory_and_lsof() {
    let dir = tempfile::tempdir().expect("home");
    let db = dir.path().join("chat.db");
    let [main, wal, shm] = db_paths(&db);
    for path in [&main, &wal, &shm] {
        fs::write(path, []).expect("create");
    }
    let mut disappearing = [wal, shm].into_iter();
    let holders = scan_holders(&db, || {
        if let Some(path) = disappearing.next() {
            fs::remove_file(path)?;
        }
        Ok(())
    })
    .await
    .expect("bounded rescan");
    assert!(holders.is_empty());
    assert_eq!(disappearing.len(), 0);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn only_the_managed_single_chat_worker_can_be_stopped() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().expect("home");
    let dir = root
        .path()
        .canonicalize()
        .expect("path")
        .join("conversations");
    fs::create_dir(&dir).expect("directory");
    let executable = dir.join("agy");
    symlink("/bin/cat", &executable).expect("fixture executable");
    let db = dir.join("chat.db");
    let sibling = dir.join("other.db");
    for file in [&db, &sibling] {
        fs::write(file, []).expect("db");
    }
    let clock = ManualClock::new(chrono::DateTime::UNIX_EPOCH);
    for (managed, shared) in [(false, false), (true, true), (true, false)] {
        // Keep stdin open and hold the chat descriptors until the child exits.
        let mut child = Command::new("/bin/zsh")
            .args([
                "-fc",
                r#"exec "$1" acp --worker - 3<"$2" 4<"$3""#,
                "fixture",
            ])
            .arg(&executable)
            .arg(&db)
            .arg(if shared { &sibling } else { &db })
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("worker");
        let pid = child.id().expect("pid");
        let front = ManagedFront {
            pid: if managed { std::process::id() } else { pid },
            retirement: Default::default(),
            executable: executable.clone(),
        };
        assert!(open_holders(&db).await.expect("scan").contains(&pid));
        assert_eq!(
            verified_worker(&front, pid, &db)
                .await
                .expect("worker check"),
            managed && !shared
        );
        let clear = holders_quiesced(&clock, &db, &front).await;
        assert_eq!(clear, managed && !shared);
        if clear {
            assert!(!child.wait().await.expect("exit").success());
        } else {
            assert!(child.try_wait().expect("status").is_none());
            child.kill().await.expect("stop fixture");
        }
    }
}

#[cfg(target_os = "macos")]
async fn holders_quiesced(clock: &ManualClock, db: &Path, front: &ManagedFront) -> bool {
    let drive = async {
        loop {
            tokio::task::yield_now().await;
            if !clock.active_waits().is_empty() {
                clock.advance(Duration::from_millis(100)).expect("advance");
            }
        }
    };
    tokio::select! {answer=quiesce(db,Some(front),clock,Duration::ZERO)=>answer.expect("quiesce"),()=drive=>unreachable!()}
}
