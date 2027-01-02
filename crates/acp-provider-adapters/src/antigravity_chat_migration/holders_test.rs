use super::*;
#[cfg(target_os = "macos")]
use router_clock::ManualClock;
use std::fs;
#[cfg(target_os = "macos")]
use std::process::Stdio;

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
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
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
    let alias = root.path().join("profile/conversations");
    fs::create_dir(root.path().join("profile")).unwrap();
    symlink(&dir, &alias).unwrap();
    for (managed, shared, linked) in [
        (false, false, false),
        (true, true, false),
        (true, false, false),
        (true, false, true),
    ] {
        let db = if linked {
            alias.join("chat.db")
        } else {
            dir.join("chat.db")
        };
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
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("worker");
        let pid = child.id().expect("pid");
        // spawn confirms zsh started. Only cat can echo after both redirects and exec.
        child
            .stdin
            .as_mut()
            .expect("worker stdin")
            .write_all(b"ready\n")
            .await
            .expect("probe");
        let mut echo = [0; 6];
        child
            .stdout
            .as_mut()
            .expect("worker stdout")
            .read_exact(&mut echo)
            .await
            .expect("worker ready");
        assert_eq!(&echo, b"ready\n");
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

#[cfg(target_os = "linux")]
#[tokio::test]
async fn unlinked_sidecar_stays_visible_and_a_sibling_blocks_worker_retirement() {
    let root = tempfile::tempdir().expect("profile");
    let directory = root.path().join("conversations");
    fs::create_dir(&directory).expect("conversations");
    let db = directory.join("chat.db");
    let wal = db.with_extension("db-wal");
    let held = fs::File::create(&wal).expect("open WAL");
    fs::remove_file(&wal).expect("unlink WAL");
    let pid = std::process::id();
    assert!(open_holders(&db).await.expect("holders").contains(&pid));
    assert!(linux_holders::holds_only_chat(pid, &db).expect("target only"));
    let sibling = fs::File::create(directory.join("other.db")).expect("sibling");
    assert!(!linux_holders::holds_only_chat(pid, &db).expect("both chats"));
    drop((sibling, held));
    assert!(!open_holders(&db).await.expect("closed").contains(&pid));
}
