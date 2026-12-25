//! Reconcile an uncertain transaction at the writer's first failed id lookup.
use super::*;
use tokio::sync::broadcast::error::TryRecvError;

fn lookup_failed() -> SessionLogStoreError {
    SessionLogStoreError::Store {
        trouble: SessionLogTrouble::Io,
        source: sqlx::Error::Io(std::io::Error::other("receipt read unavailable")),
    }
}

fn assert_live_events(cut: &mut SessionLiveCut, expected: &[NewSessionLogEvent]) {
    for event in expected {
        let SessionLiveChange::Saved(saved) = cut.changes.try_recv().unwrap() else {
            panic!("expected a durable event");
        };
        assert_eq!(saved.event_id, event.event_id);
        assert_eq!(saved.record.payload, event.payload);
    }
    assert_eq!(cut.changes.try_recv(), Err(TryRecvError::Empty));
}

#[tokio::test]
async fn failed_first_lookup_recovers_each_event_once_before_or_after_a_reader_joins() {
    for landed in [false, true] {
        for join_before_retry in [false, true] {
            check_lost_answer(landed, join_before_retry).await;
        }
    }
}

async fn check_lost_answer(landed: bool, join_before_retry: bool) {
    let root = tempfile::tempdir().unwrap();
    let (writer, task) = open(root.path(), manual_clock()).await;
    writer.run_startup_recovery().await.unwrap();
    let session = session_input("uncertain");
    writer.ensure_session(&session).await.unwrap();
    let key = &session.session_key;
    let mut before = writer
        .capture_head_and_subscribe(key)
        .await
        .unwrap()
        .unwrap();
    let events = vec![
        turn_started(&writer, "first"),
        turn_started(&writer, "second"),
    ];
    // The transaction either landed in the real file, or did not. At the
    // writer's reconciliation boundary only the first failed read is injected.
    if landed {
        writer
            .store
            .lock()
            .await
            .commit_group(
                &[SessionLogGroupMember::Events {
                    session_key: key.clone(),
                    events: events.clone(),
                }],
                0,
            )
            .await
            .unwrap();
    }
    let request = events_request(key, events.clone());
    assert_eq!(
        writer.live.reconcile_events(&request, Err(lookup_failed())),
        None
    );
    assert_live_events(&mut before, &[]);

    let mut during = if join_before_retry {
        writer.capture_head_and_subscribe(key).await.unwrap()
    } else {
        None
    };
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    let lookup = writer.lookup_commit(key, &events).await.unwrap();
    assert_eq!(lookup.is_some(), landed);
    let receipt = match lookup {
        Some(receipt) => receipt,
        None => writer
            .commit_events(key.clone(), None, events.clone())
            .await
            .unwrap(),
    };
    assert_eq!(receipt.durable_end(), Some(2));
    assert_eq!(
        writer.lookup_commit(key, &events).await.unwrap(),
        Some(receipt)
    );
    let mut after = writer
        .capture_head_and_subscribe(key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.durable_head, 0);
    assert_live_events(&mut before, &events);
    if let Some(cut) = &mut during {
        if landed {
            assert_eq!(cut.durable_head, 2);
            assert_live_events(cut, &[]);
        } else {
            assert_eq!(cut.durable_head, 0);
            assert_live_events(cut, &events);
        }
    }
    assert_eq!(after.durable_head, 2);
    assert_live_events(&mut after, &[]);
    let cut = writer.durable_cut(key, 0).await.unwrap().unwrap();
    let expected = events
        .into_iter()
        .map(|event| (event.event_id, event.payload))
        .collect::<Vec<_>>();
    assert_eq!(
        cut.events
            .into_iter()
            .map(|event| (event.event_id, event.record.payload))
            .collect::<Vec<_>>(),
        expected
    );
    stop.cancel();
    running.await.unwrap();
}

#[tokio::test]
async fn a_later_save_cannot_overtake_an_uncertain_commit_on_the_live_stream() {
    let root = tempfile::tempdir().unwrap();
    let (writer, task) = open(root.path(), manual_clock()).await;
    writer.run_startup_recovery().await.unwrap();
    let session = session_input("ordered");
    writer.ensure_session(&session).await.unwrap();
    let key = &session.session_key;
    let mut live = writer
        .capture_head_and_subscribe(key)
        .await
        .unwrap()
        .unwrap();
    let first = turn_started(&writer, "first");
    let second = turn_started(&writer, "second");
    writer
        .store
        .lock()
        .await
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![first.clone()],
            }],
            0,
        )
        .await
        .unwrap();
    let request = events_request(key, vec![first.clone()]);
    assert_eq!(
        writer.live.reconcile_events(&request, Err(lookup_failed())),
        None
    );

    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    let receipt = writer
        .commit_events(key.clone(), None, vec![second.clone()])
        .await
        .unwrap();
    assert_eq!(receipt.durable_end(), Some(2));
    assert_live_events(&mut live, &[first.clone(), second]);
    let late = writer.lookup_commit(key, &[first]).await.unwrap().unwrap();
    assert_eq!(late.durable_end(), Some(1));
    assert_live_events(&mut live, &[]);
    stop.cancel();
    running.await.unwrap();
}

#[tokio::test]
async fn dropping_the_writer_task_wakes_waiters_and_rejects_new_work() {
    let root = tempfile::tempdir().unwrap();
    let (writer, task) = open(root.path(), manual_clock()).await;
    writer.run_startup_recovery().await.unwrap();
    let closed = writer.closed();
    tokio::pin!(closed);
    assert!(futures_util::poll!(&mut closed).is_pending());
    assert!(!writer.is_closed());
    drop(task);
    assert!(futures_util::poll!(&mut closed).is_ready());
    assert!(writer.is_closed());
    assert_eq!(
        writer
            .commit_events(
                SessionLogKey::new("after"),
                None,
                vec![turn_started(&writer, "late")]
            )
            .await,
        Err(SessionLogCommitFailure::WriterStopped)
    );
    assert!(writer.is_idle());
}
