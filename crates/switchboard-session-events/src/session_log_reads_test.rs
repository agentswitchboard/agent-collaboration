use super::{manual_clock, open, session_input, turn_started};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn saves_pass_a_held_sqlite_statement_and_stop_drains_it_unless_interrupted() {
    for interrupt in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (writer, task) = open(root.path(), manual_clock()).await;
        writer.run_startup_recovery().await.unwrap();
        let session = session_input("first");
        let head = writer.ensure_session(&session).await.unwrap();
        let stop = CancellationToken::new();
        let running = tokio::spawn(task.run(stop.clone()));
        let (entered, inside) = oneshot::channel();
        let (release, allowed) = oneshot::channel();
        let reading = {
            let writer = writer.clone();
            let key = session.session_key.clone();
            tokio::spawn(async move {
                writer
                    .reader
                    .get()
                    .unwrap()
                    .pause_head_for_test(&key, entered, allowed)
                    .await
                    .unwrap()
            })
        };
        inside.await.unwrap();
        for input in [session.clone(), session_input("second")] {
            let receipt = writer
                .commit_events(
                    input.session_key.clone(),
                    Some(input),
                    vec![turn_started(&writer, "t1")],
                )
                .await
                .unwrap();
            assert_eq!(receipt.durable_end(), Some(1));
        }
        stop.cancel();
        running.await.unwrap();
        let interrupt_stop = CancellationToken::new();
        let closing = writer.close_log(&interrupt_stop);
        tokio::pin!(closing);
        assert!(futures_util::poll!(&mut closing).is_pending());
        assert!(writer.saved_head(&session.session_key).await.is_err());
        assert_eq!(
            writer
                .head(&session.session_key)
                .await
                .unwrap()
                .unwrap()
                .newest_event_number,
            1
        );
        if interrupt {
            interrupt_stop.cancel();
            closing.await.unwrap();
            assert!(writer.head(&session.session_key).await.is_err());
            release.send(()).unwrap();
        } else {
            release.send(()).unwrap();
            closing.await.unwrap();
            assert!(
                !root
                    .path()
                    .join(format!(
                        "{}-wal",
                        switchboard_session_log::SESSION_LOG_FILE_NAME
                    ))
                    .exists()
            );
        }
        assert_eq!(reading.await.unwrap().unwrap().history_id, head.history_id);
        assert!(writer.head(&session.session_key).await.is_err());
    }
}

#[tokio::test]
async fn gap_repair_never_skips_the_first_event_of_a_replacement_history() {
    let root = tempfile::tempdir().unwrap();
    let (writer, task) = open(root.path(), manual_clock()).await;
    writer.run_startup_recovery().await.unwrap();
    let session = session_input("replaced");
    let old = writer.ensure_session(&session).await.unwrap();
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    let key = &session.session_key;
    writer
        .commit_events(key.clone(), None, vec![turn_started(&writer, "old")])
        .await
        .unwrap();
    let new = writer.replace_history(key, false).await.unwrap();
    let first = turn_started(&writer, "new");
    writer
        .commit_events(key.clone(), None, vec![first.clone()])
        .await
        .unwrap();
    let gap = writer
        .durable_cut_after(key, Some(&old.history_id), 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(gap.history_id, new);
    assert_eq!(gap.events_after, 0);
    assert!(
        matches!(gap.events.as_slice(),[row] if row.event_number==1 && row.event_id==first.event_id)
    );
    stop.cancel();
    running.await.unwrap();
}

#[tokio::test]
async fn a_missing_reader_file_fails_startup_without_opening_readiness() {
    // The writer keeps its open file. Only a new connection must resolve the original path.
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("original");
    std::fs::create_dir(&directory).unwrap();
    let (writer, _task) = open(&directory, manual_clock()).await;
    let readiness = writer.readiness();
    std::fs::rename(&directory, root.path().join("moved")).unwrap();
    let error = writer
        .run_startup_recovery()
        .await
        .expect_err("reader open must fail");
    let switchboard_session_log::SessionLogStoreError::Store { source, trouble } = error else {
        panic!("missing SQLite cause")
    };
    assert_eq!(trouble, switchboard_session_log::SessionLogTrouble::Io);
    assert_eq!(
        source.as_database_error().unwrap().code().as_deref(),
        Some("14")
    );
    assert!(!readiness.is_ready());
    assert!(writer.reader.get().is_none());
}
