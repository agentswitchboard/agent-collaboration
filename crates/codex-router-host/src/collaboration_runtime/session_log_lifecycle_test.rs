use std::sync::{Arc, Mutex};

use sqlx::Connection as _;
use switchboard_approval_custody::{ApprovalWaitForceCallbacks, WaitLogClose, WaitLogLink};
use switchboard_session_events::{
    ApprovalWaitRecord, DraftLayoutRollout, RecordingBudget, SessionLogWriter, session_log_input,
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::SessionLogLifecycle;

/// A fixed UUIDv7, never read from the wall clock.
fn fixed_v7(seconds: u64) -> uuid::Uuid {
    uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        1_765_000_000 + seconds,
        0,
    ))
}

async fn stored_wait_state(path: &std::path::Path, private_ref: &str) -> Option<String> {
    let mut connection = sqlx::SqliteConnection::connect(&format!("sqlite://{}", path.display()))
        .await
        .expect("an independent reader of the session log");
    sqlx::query_scalar("SELECT local_state FROM approval_waits WHERE private_ref = ?")
        .bind(private_ref)
        .fetch_optional(&mut connection)
        .await
        .expect("read the wait")
}

/// A running session log holding one open approval wait, and the Host's lifecycle around it.
struct LogWithOneOpenWait {
    _root: tempfile::TempDir,
    path: std::path::PathBuf,
    writer: Arc<SessionLogWriter>,
    lifecycle: SessionLogLifecycle,
    private_ref: String,
}

impl LogWithOneOpenWait {
    async fn open() -> Self {
        let root = tempfile::tempdir().expect("temporary root");
        let path = root
            .path()
            .join(switchboard_session_events::SESSION_LOG_FILE_NAME);
        let clock: Arc<dyn router_clock::RuntimeClock> =
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let (writer, writer_task) =
            SessionLogWriter::open(&path, clock, RecordingBudget::default())
                .await
                .expect("session log");
        writer.run_startup_recovery().await.expect("startup repair");
        let lifecycle = SessionLogLifecycle::start(
            writer_task,
            writer.attach_draft_journal(DraftLayoutRollout::ReplaceThenAppend),
        );
        let session: message_board::SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint": {"serviceId": fixed_v7(1), "endpointId": "claude-local"},
            "sessionId": fixed_v7(2),
        }))
        .expect("session");
        let private_ref = fixed_v7(3).to_string();
        writer
            .force_wait_open(
                session_log_input(&session),
                ApprovalWaitRecord {
                    private_ref: private_ref.clone(),
                    turn_id: None,
                    item_id: None,
                },
                fixed_v7(4).to_string(),
            )
            .await
            .expect("the wait's open is saved");
        Self {
            _root: root,
            path,
            writer,
            lifecycle,
            private_ref,
        }
    }

    /// The wait's close as custody hands it to the log: the same turn and item as its open
    /// (none).
    fn close(&self) -> WaitLogClose {
        WaitLogClose {
            private_ref: workspace_ids::ApprovalRequestId::try_from(self.private_ref.clone())
                .expect("a UUIDv7 request id"),
            link: WaitLogLink {
                turn_id: String::new(),
                item_id: None,
            },
        }
    }

    async fn state(&self) -> Option<String> {
        stored_wait_state(&self.path, &self.private_ref).await
    }

    async fn lock_holder(&self) -> sqlx::SqliteConnection {
        let mut holder =
            sqlx::SqliteConnection::connect(&format!("sqlite://{}", self.path.display()))
                .await
                .expect("another connection");
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut holder)
            .await
            .expect("the other connection takes the write lock");
        holder
    }
}

/// Custody as the clean stop sees it: a close the log could not save is kept, and its retry
/// hands every kept close back through the Host's real close path, as custody's own retry does
/// (custody's half is `wait_log_gate_test::a_kept_close_is_saved_by_one_retry_when_no_later_custody_step_comes`).
struct CustodyKeepingCloses {
    effects: super::ApprovalLogEffects,
    writer: Arc<SessionLogWriter>,
    kept: Mutex<Vec<WaitLogClose>>,
    /// Told once, when the log first answers a close not saved.
    first_kept: Mutex<Option<oneshot::Sender<()>>>,
}

impl CustodyKeepingCloses {
    fn attach(log: &LogWithOneOpenWait, kept: Vec<WaitLogClose>) -> Arc<Self> {
        let effects = log.lifecycle.approval_log_effects();
        let custody = Arc::new(Self {
            effects: effects.clone(),
            writer: Arc::clone(&log.writer),
            kept: Mutex::new(kept),
            first_kept: Mutex::default(),
        });
        let callbacks: Arc<dyn ApprovalWaitForceCallbacks> = custody.clone();
        effects.attach_custody(Arc::downgrade(&callbacks));
        custody
    }
}

impl ApprovalWaitForceCallbacks for CustodyKeepingCloses {
    fn on_wait_forced(
        &self,
        _waiting_request: &switchboard_approval_ports::WaitingRequestId,
        _outcome: switchboard_approval_custody::WaitForceOutcome,
    ) {
    }

    fn on_wait_close_not_saved(&self, close: WaitLogClose) {
        self.kept.lock().expect("kept closes").push(close);
        if let Some(first_kept) = self.first_kept.lock().expect("notice").take() {
            let _sent = first_kept.send(());
        }
    }

    fn retry_unsaved_log_work(&self) {
        let kept = std::mem::take(&mut *self.kept.lock().expect("kept closes"));
        for close in kept {
            self.effects
                .save_wait_close(Arc::clone(&self.writer), close);
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_second_interrupt_ends_only_the_approval_wait_while_hangups_keep_it_running() {
    use futures_util::{poll, stream};
    use tokio::{signal::unix::SignalKind, sync::mpsc};

    let mut log = LogWithOneOpenWait::open().await;
    let (release_effect, wait_effect) = oneshot::channel::<()>();
    let effects = log.lifecycle.approval_log_effects();
    effects.spawn(async move { wait_effect.await.unwrap() });
    let draft_stop = log.lifecycle.draft_stop.clone();
    let (release_draft, wait_draft) = oneshot::channel::<()>();
    log.lifecycle
        .drafts
        .spawn(async move { wait_draft.await.unwrap() });
    // Keep the writer join open so that cancelling the entire shutdown is detectable.
    let writer_stop = log.lifecycle.writer_stop.clone();
    let (release_writer, wait_writer) = oneshot::channel::<()>();
    log.lifecycle
        .writer
        .spawn(async move { wait_writer.await.unwrap() });

    let (send, mut recv) = mpsc::unbounded_channel();
    let requested = CancellationToken::new();
    let now = CancellationToken::new();
    let listener = crate::lifecycle_owner::watch_stop_signals(
        stream::poll_fn(|cx| recv.poll_recv(cx)),
        requested.clone(),
        now.clone(),
    );
    tokio::pin!(listener);
    send.send(SignalKind::hangup()).unwrap();
    assert!(poll!(&mut listener).is_pending());
    assert!(requested.is_cancelled());
    let stop = log.lifecycle.drain_then_stop(&now);
    tokio::pin!(stop);
    assert!(poll!(&mut stop).is_pending());
    send.send(SignalKind::hangup()).unwrap();
    assert!(poll!(&mut listener).is_pending());
    assert!(poll!(&mut stop).is_pending());
    assert!(!writer_stop.is_cancelled());

    send.send(SignalKind::interrupt()).unwrap();
    assert!(poll!(&mut listener).is_ready());
    assert!(poll!(&mut stop).is_pending());
    assert!(draft_stop.is_cancelled());
    assert!(!writer_stop.is_cancelled());
    release_draft.send(()).unwrap();
    tokio::select! {
        () = writer_stop.cancelled() => {}
        result = &mut stop => panic!("stop skipped the held writer: {result:?}"),
    }
    assert!(writer_stop.is_cancelled());
    release_writer.send(()).unwrap();
    stop.await.unwrap();
    release_effect.send(()).unwrap();
    effects.finish().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn a_close_kept_after_a_failed_save_is_saved_by_a_clean_stop_with_no_later_custody_step() {
    let mut log = LogWithOneOpenWait::open().await;
    // Its close failed to save earlier, so custody keeps it; nothing else happens before the
    // Host stops.
    let _custody = CustodyKeepingCloses::attach(&log, vec![log.close()]);
    let before_stop = log.state().await;

    let stopped = log
        .lifecycle
        .drain_then_stop(&CancellationToken::new())
        .await;
    let after_stop = log.state().await;

    assert_eq!(before_stop.as_deref(), Some("open"));
    assert!(stopped.is_ok(), "the writer stopped cleanly: {stopped:?}");
    assert_eq!(
        after_stop.as_deref(),
        Some("closed"),
        "the kept close was retried and saved before the writer stopped"
    );
}

/// The Verifier's ordering: a close is still in flight when the clean stop begins, its first
/// save fails (another connection holds the write lock) so custody keeps it, and the lock is
/// gone before the in-flight task ends. The stop waits for that task first, then retries the
/// kept close, and saves it before the writer stops. Only the stop's own hold keeps custody
/// alive by then, as in the Host, where the owners of custody stop first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_whose_save_fails_during_the_stop_drain_is_retried_before_the_writer_stops() {
    let log = LogWithOneOpenWait::open().await;
    let custody = CustodyKeepingCloses::attach(&log, Vec::new());
    let (first_kept, kept_once) = oneshot::channel();
    *custody.first_kept.lock().expect("notice") = Some(first_kept);
    let stop_hold = log.lifecycle.keep_approval_custody();
    drop(custody);
    let mut holder = log.lock_holder().await;
    let (start, started) = oneshot::channel::<()>();
    let (report, first_save) = oneshot::channel();
    let (unlock, unlocked) = oneshot::channel::<()>();
    let effects = log.lifecycle.approval_log_effects();
    let close_effects = effects.clone();
    let close_writer = Arc::clone(&log.writer);
    let close = log.close();
    // In flight across the drain: it starts the close once the stop has begun, and ends only
    // after the lock is gone.
    effects.spawn(async move {
        started.await.expect("started");
        close_effects.save_wait_close(close_writer, close);
        let _sent = report.send(kept_once.await.is_ok());
        unlocked.await.expect("unlocked");
    });
    let LogWithOneOpenWait {
        _root,
        path,
        writer: _writer,
        mut lifecycle,
        private_ref,
    } = log;
    let stopping = tokio::spawn(async move {
        let stopped = lifecycle.drain_then_stop(&CancellationToken::new()).await;
        drop(stop_hold);
        stopped
    });

    start
        .send(())
        .expect("the close starts while the stop drains");
    let first_save_failed = first_save.await.expect("the first save answered");
    sqlx::query("ROLLBACK")
        .execute(&mut holder)
        .await
        .expect("the lock is gone");
    unlock.send(()).expect("the in-flight task ends");
    let stopped = stopping.await.expect("stop task");
    let after_stop = stored_wait_state(&path, &private_ref).await;

    assert!(
        first_save_failed,
        "the close's first save failed during the drain and custody kept it"
    );
    assert!(stopped.is_ok(), "the writer stopped cleanly: {stopped:?}");
    assert_eq!(
        after_stop.as_deref(),
        Some("closed"),
        "the kept close was retried after the drain and saved before the writer stopped"
    );
}

/// The lock outlasts the stop's one retry: the close is kept again, and the stop says so
/// rather than reporting a clean stop over a wait still open in the log.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_whose_final_close_retry_fails_reports_the_wait_left_open() {
    let mut log = LogWithOneOpenWait::open().await;
    let custody = CustodyKeepingCloses::attach(&log, vec![log.close()]);
    let mut holder = log.lock_holder().await;

    let stopped = log
        .lifecycle
        .drain_then_stop(&CancellationToken::new())
        .await;
    sqlx::query("ROLLBACK")
        .execute(&mut holder)
        .await
        .expect("the lock is gone");
    let after_stop = log.state().await;
    let kept_again = custody.kept.lock().expect("kept closes").len();

    assert_eq!(
        stopped.map_err(|failure| failure.to_string()),
        Err(
            "1 approval wait close(s) were not saved before the session log stopped; the next \
             start closes those waits as interrupted"
                .to_owned()
        ),
        "the stop fails, naming the close left unsaved"
    );
    assert_eq!(
        after_stop.as_deref(),
        Some("open"),
        "the wait is still open"
    );
    assert_eq!(
        kept_again, 1,
        "custody kept the close the retry could not save"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn an_approval_log_effect_in_flight_at_shutdown_is_saved_before_the_writer_stops() {
    let root = tempfile::tempdir().expect("temporary root");
    let path = root
        .path()
        .join(switchboard_session_events::SESSION_LOG_FILE_NAME);
    let clock: Arc<dyn router_clock::RuntimeClock> =
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (writer, writer_task) = SessionLogWriter::open(&path, clock, RecordingBudget::default())
        .await
        .expect("session log");
    writer.run_startup_recovery().await.expect("startup repair");
    let mut lifecycle = SessionLogLifecycle::start(
        writer_task,
        writer.attach_draft_journal(DraftLayoutRollout::ReplaceThenAppend),
    );
    let session: message_board::SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": fixed_v7(1), "endpointId": "claude-local"},
        "sessionId": fixed_v7(2),
    }))
    .expect("session");
    let private_ref = fixed_v7(3).to_string();
    let (release, released) = oneshot::channel::<()>();
    let (answer, answered) = oneshot::channel();
    let effect_writer = Arc::clone(&writer);
    let effect_ref = private_ref.clone();
    lifecycle.approval_log_effects().spawn(async move {
        released.await.expect("released");
        let saved = effect_writer
            .force_wait_open(
                session_log_input(&session),
                ApprovalWaitRecord {
                    private_ref: effect_ref,
                    turn_id: None,
                    item_id: None,
                },
                fixed_v7(4).to_string(),
            )
            .await;
        let _sent = answer.send(saved.is_ok());
    });

    let stopping =
        tokio::spawn(async move { lifecycle.drain_then_stop(&CancellationToken::new()).await });
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    release.send(()).expect("the effect still waits");
    let stopped = stopping.await.expect("shutdown task");
    let effect_saved = answered.await.expect("the effect answered");
    let stored = stored_wait_state(&path, &private_ref).await;

    assert!(stopped.is_ok(), "the writer stopped cleanly");
    assert!(effect_saved, "the in-flight force was saved, not cut off");
    assert!(
        stored.is_some(),
        "an independent reader finds the wait's record"
    );
}

async fn stream_open_reply(
    writer: &SessionLogWriter,
) -> (
    switchboard_session_log::SessionLogKey,
    switchboard_session_payloads::ItemId,
) {
    use switchboard_session_events::{LivePartKind, LiveTextAddition};
    use switchboard_session_log::{SessionLogEventPayload, SessionLogKey, SessionLogSessionInput};
    use switchboard_session_payloads::{
        AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody,
    };
    let key = SessionLogKey::new("lifecycle");
    let item = Item {
        id: "reply".parse().expect("item"),
        turn: None,
        order: 1.into(),
        first_seen_at_ms: FirstSeenAtMs::try_from(0).expect("time"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group".parse().expect("group"),
                order: 1.into(),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(""),
            },
        },
    };
    let id = item.id.clone();
    writer
        .commit_events(
            key.clone(),
            Some(SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: None,
            }),
            vec![writer.new_event(SessionLogEventPayload::ItemOpened { item })],
        )
        .await
        .expect("opened");
    let part = "part".parse().expect("part");
    writer
        .begin_live_part(&key, &id, &part, LivePartKind::Text, 1)
        .expect("begin");
    writer
        .append_live_text(
            &key,
            LiveTextAddition {
                item_id: id.clone(),
                part_id: part,
                part_revision: 1,
                from_byte: 0,
                text: "in progress".into(),
            },
        )
        .expect("append");
    (key, id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_during_a_draft_commit_keeps_the_writer_alive_until_the_row_lands() {
    use router_clock::{ManualClock, RuntimeClock as _};
    use switchboard_session_events::DRAFT_SAVE_TICK;
    use switchboard_session_log::{SessionLogFaultPoint, SessionLogStore};

    let root = tempfile::tempdir().expect("private root");
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (entered, mut pending) = tokio::sync::mpsc::unbounded_channel();
    let (committed, mut observed) = tokio::sync::mpsc::unbounded_channel();
    let draft_commit = Mutex::new(None);
    let path = root.path().join("log.sqlite");
    let store = SessionLogStore::open(&path)
        .await
        .expect("writer")
        .with_probe(Box::new(move |point| match point {
            SessionLogFaultPoint::DraftSaved => {
                // SQLite has inserted the draft, but the transaction is still open.
                let (release, held) = std::sync::mpsc::channel::<CancellationToken>();
                entered.send(release).expect("announce held draft");
                let stop = tokio::task::block_in_place(|| held.recv()).expect("release draft");
                *draft_commit.lock().expect("draft commit") = Some(stop);
            }
            SessionLogFaultPoint::AfterCommit => {
                if let Some(stop) = draft_commit.lock().expect("draft commit").take() {
                    committed
                        .send(stop.is_cancelled())
                        .expect("report writer state");
                }
            }
            _ => {}
        }));
    let (writer, task) =
        SessionLogWriter::with_store(store, clock.clone(), RecordingBudget::default());
    writer.run_startup_recovery().await.expect("repair");
    let journal = writer.attach_draft_journal(DraftLayoutRollout::ReplaceThenAppend);
    let mut lifecycle = SessionLogLifecycle::start(task, journal);
    let (key, id) = stream_open_reply(&writer).await;
    clock
        .not_due_check_now(clock.monotonic_now().after(DRAFT_SAVE_TICK))
        .await;
    clock.advance(DRAFT_SAVE_TICK).expect("start save");
    let release = pending.recv().await.expect("draft transaction held");

    let (draft_stop, writer_stop) = (lifecycle.draft_stop.clone(), lifecycle.writer_stop.clone());
    let stopping =
        tokio::spawn(async move { lifecycle.drain_then_stop(&CancellationToken::new()).await });
    draft_stop.cancelled().await;
    assert!(!writer_stop.is_cancelled());
    release.send(writer_stop.clone()).expect("still saving");

    let stopped_at_commit = observed.recv().await.expect("draft committed");
    stopping.await.expect("joined").expect("drained");
    assert!(!stopped_at_commit);
    assert!(writer_stop.is_cancelled());
    let mut reopened = SessionLogStore::open(&path).await.expect("reopen");
    let draft = reopened.draft_texts(&key, id.as_str()).await;
    let rows = draft.expect("read committed draft");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows.first().expect("draft").text, "in progress");
    reopened.close().await.expect("close");
}

#[tokio::test]
async fn the_journal_ticks_and_drains_before_the_writer_is_released() {
    use router_clock::{ManualClock, RuntimeClock as _};
    use switchboard_session_events::DRAFT_SAVE_TICK;
    use switchboard_session_log::{SessionLogFaultPoint, SessionLogStore};
    let root = tempfile::tempdir().expect("private root");
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (committed, mut commits) = tokio::sync::watch::channel(());
    let store = SessionLogStore::open(&root.path().join("log.sqlite"))
        .await
        .expect("writer")
        .with_probe(Box::new(move |point| {
            if point == SessionLogFaultPoint::AfterCommit {
                committed.send_replace(());
            }
        }));
    let (writer, task) =
        SessionLogWriter::with_store(store, clock.clone(), RecordingBudget::default());
    writer.run_startup_recovery().await.expect("repair");
    let journal = writer.attach_draft_journal(DraftLayoutRollout::ReplaceThenAppend);
    let released = Arc::downgrade(&journal);
    let mut lifecycle = SessionLogLifecycle::start(task, journal);
    let (key, id) = stream_open_reply(&writer).await;
    clock
        .not_due_check_now(clock.monotonic_now().after(DRAFT_SAVE_TICK))
        .await;
    assert!(
        writer
            .draft_texts(&key, &id)
            .await
            .expect("before tick")
            .is_empty()
    );
    commits.mark_unchanged();
    clock.advance(DRAFT_SAVE_TICK).expect("tick");
    commits.changed().await.expect("draft commit");
    let rows = writer.draft_texts(&key, &id).await.expect("saved");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows.first().expect("draft").text, "in progress");

    // Hold the journal join open. The writer must still be available at this boundary.
    let draft_stop = lifecycle.draft_stop.clone();
    let writer_stop = lifecycle.writer_stop.clone();
    let (release, held) = oneshot::channel();
    lifecycle.drafts.spawn(async move {
        held.await.expect("release journal");
    });
    let stopping =
        tokio::spawn(async move { lifecycle.drain_then_stop(&CancellationToken::new()).await });
    draft_stop.cancelled().await;
    assert!(!writer_stop.is_cancelled());
    release.send(()).expect("join still held");
    stopping.await.expect("joined").expect("drained");
    assert!(writer_stop.is_cancelled());
    assert!(released.upgrade().is_none());
    assert_eq!(Arc::strong_count(&writer), 1);
    writer.close_when_last().await.expect("close");
}

#[tokio::test]
async fn the_host_observes_either_log_task_stopping_while_the_other_is_live() {
    for (drafts, expected) in [
        (true, "the draft journal stopped unexpectedly"),
        (false, "the session log writer stopped unexpectedly"),
    ] {
        let mut log = LogWithOneOpenWait::open().await;
        if drafts {
            log.lifecycle.draft_stop.cancel();
        } else {
            log.lifecycle.writer_stop.cancel();
        }
        let failure = log.lifecycle.writer_stopped().await;
        assert_eq!(failure.to_string(), expected);
        log.lifecycle
            .drain_then_stop(&CancellationToken::new())
            .await
            .expect("drain the survivor");
        drop(log.lifecycle);
        assert_eq!(Arc::strong_count(&log.writer), 1);
    }
}
