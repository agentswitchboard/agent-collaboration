use std::sync::{Arc, Mutex, mpsc};

use router_clock::ManualClock;
use switchboard_session_events::{RecordingBudget, SessionLogWriter};
use switchboard_session_log::{
    SessionLogEventPayload, SessionLogFaultPoint, SessionLogKey, SessionLogSessionInput,
    SessionLogStore,
};
use tokio_util::sync::CancellationToken;

use super::has_log_for_watch;

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_turn_watch_waits_for_a_first_save_but_shutdown_does_not() {
    let root = tempfile::tempdir().expect("log directory");
    let (entered, held) = tokio::sync::oneshot::channel();
    let (resume, release) = mpsc::channel();
    let pause = Mutex::new(Some((entered, release)));
    let store = SessionLogStore::open(&root.path().join("log.sqlite"))
        .await
        .expect("open log")
        .with_probe(Box::new(move |point| {
            if point == SessionLogFaultPoint::BeforeCommit
                && let Some((entered, release)) = pause.lock().expect("probe").take()
            {
                let _ = entered.send(());
                let _ = release.recv();
            }
        }));
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (writer, task) = SessionLogWriter::with_store(store, clock, RecordingBudget::default());
    writer.run_startup_recovery().await.expect("ready");
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    let key = SessionLogKey::new("watch");
    assert!(!has_log_for_watch(&writer, &key, &stop).await);
    let saved = writer
        .submit_events(
            key.clone(),
            Some(SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: None,
            }),
            vec![writer.new_event(SessionLogEventPayload::TurnStarted {
                turn_id: "first".parse().expect("turn"),
            })],
        )
        .expect("submit");
    held.await.expect("save held");
    let shutdown = CancellationToken::new();
    let cancelled = has_log_for_watch(&writer, &key, &shutdown);
    let continuing = has_log_for_watch(&writer, &key, &stop);
    tokio::pin!(cancelled, continuing);
    let observe = async {
        for _ in 0..8 {
            assert!(writer.saved_head(&key).await.expect("reader").is_none());
        }
    };
    tokio::select! {
        biased;
        result = &mut cancelled => panic!("watch answered before shutdown: {result}"),
        result = &mut continuing => panic!("watch answered before commit: {result}"),
        () = observe => {}
    }
    shutdown.cancel();
    assert!(!cancelled.await);
    resume.send(()).expect("resume");
    saved.await.expect("answer").expect("committed");
    assert!(continuing.await);
    stop.cancel();
    running.await.expect("stopped");
}
