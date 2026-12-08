//! V25, writer half: a lock held by another connection, a full store and a file that is not a
//! database. Recording falls behind and says why; nothing is confirmed or numbered early, no
//! earlier event is lost, and nothing is deleted or replaced (R48, A19).

use std::{path::Path, sync::Arc, time::Duration};

use router_clock::{ManualClock, RuntimeClock};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_events::{
    RecordingBehindReason, RecordingBudget, RecordingHealth, SessionLogCommitFailure,
    SessionLogReadError, SessionLogWriter,
};
use switchboard_session_log::{
    NewSessionLogEvent, SESSION_LOG_FILE_NAME, SessionLogEventContext, SessionLogEventId,
    SessionLogEventPayload, SessionLogGroupMember, SessionLogKey, SessionLogSessionInput,
    SessionLogStore, SessionLogTrouble,
};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder,
};
use tokio_util::sync::CancellationToken;

fn session_input() -> SessionLogSessionInput {
    SessionLogSessionInput {
        session_key: SessionLogKey::new("faults"),
        agent_kind: None,
        agent_session_id: None,
    }
}

fn clock() -> Arc<dyn RuntimeClock> {
    Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH))
}

async fn running_writer(store: SessionLogStore) -> (Arc<SessionLogWriter>, CancellationToken) {
    let (writer, task) = SessionLogWriter::with_store(store, clock(), RecordingBudget::default());
    writer.run_startup_recovery().await.expect("repair");
    let stop = CancellationToken::new();
    tokio::spawn(task.run(stop.clone()));
    (writer, stop)
}

/// A running writer and the one injected clock it reads.
async fn running_writer_on_clock(
    store: SessionLogStore,
) -> (Arc<SessionLogWriter>, CancellationToken, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (writer, task) = SessionLogWriter::with_store(
        store,
        Arc::clone(&clock) as Arc<dyn RuntimeClock>,
        RecordingBudget::default(),
    );
    writer.run_startup_recovery().await.expect("repair");
    let stop = CancellationToken::new();
    tokio::spawn(task.run(stop.clone()));
    (writer, stop, clock)
}

async fn start_turn(
    writer: &SessionLogWriter,
    turn: &str,
) -> Result<Vec<u64>, SessionLogCommitFailure> {
    let session = session_input();
    writer
        .commit_events(
            session.session_key.clone(),
            Some(session),
            vec![writer.new_event(SessionLogEventPayload::TurnStarted {
                turn_id: turn.parse().expect("turn id"),
            })],
        )
        .await
        .map(|committed| {
            committed
                .events
                .iter()
                .map(|event| event.event_number)
                .collect()
        })
}

async fn saved_kinds(writer: &SessionLogWriter) -> Vec<(u64, String)> {
    let head = writer
        .head(&session_input().session_key)
        .await
        .expect("head is readable")
        .expect("session log");
    writer
        .events_after(&head.history_id, 0, 100)
        .await
        .expect("events are readable")
        .into_iter()
        .map(|event| (event.event_number, event.record.payload.kind().to_owned()))
        .collect()
}

async fn other_connection(path: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .busy_timeout(Duration::ZERO),
    )
    .await
    .expect("second connection")
}

fn long_reply(text: &str) -> Item {
    Item {
        id: "long-reply".parse().expect("item id"),
        turn: Some("turn-1".parse().expect("turn id")),
        order: ItemOrder::from(1),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse().expect("group id"),
                order: ItemOrder::from(1),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text),
            },
        },
    }
}

#[tokio::test]
async fn a_lock_held_by_another_connection_delays_recording_and_numbers_nothing_until_it_clears() {
    let folder = tempfile::tempdir().expect("temp folder");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let (writer, stop) = running_writer(SessionLogStore::open(&path).await.expect("open")).await;
    let first = start_turn(&writer, "turn-1").await.expect("first save");
    let mut holder = other_connection(&path).await;
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut holder)
        .await
        .expect("other connection takes the write lock");

    let while_locked = start_turn(&writer, "turn-2").await;
    let behind = writer.recording_health(&session_input().session_key);
    let readable_while_locked = saved_kinds(&writer).await;
    sqlx::query("ROLLBACK")
        .execute(&mut holder)
        .await
        .expect("lock released");
    let after = start_turn(&writer, "turn-2")
        .await
        .expect("saved once clear");
    let current = writer.recording_health(&session_input().session_key);

    assert_eq!(first, [1]);
    assert_eq!(
        while_locked,
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Busy
        ))
    );
    assert_eq!(behind, RecordingHealth::Behind(RecordingBehindReason::Busy));
    assert_eq!(readable_while_locked, [(1, "turnStarted".to_owned())]);
    assert_eq!(after, [2], "the refused save used no number");
    assert_eq!(current, RecordingHealth::Current);
    assert_eq!(
        saved_kinds(&writer).await,
        [(1, "turnStarted".to_owned()), (2, "turnStarted".to_owned())],
        "nothing was confirmed or saved twice"
    );
    stop.cancel();
}

#[tokio::test]
async fn an_idle_writer_behind_a_busy_file_recovers_by_itself_once_the_lock_is_gone() {
    let folder = tempfile::tempdir().expect("temp folder");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let (writer, stop, clock) =
        running_writer_on_clock(SessionLogStore::open(&path).await.expect("open")).await;
    start_turn(&writer, "turn-1").await.expect("first save");
    let mut holder = other_connection(&path).await;
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut holder)
        .await
        .expect("other connection takes the write lock");
    let refused = start_turn(&writer, "turn-2").await;
    sqlx::query("ROLLBACK")
        .execute(&mut holder)
        .await
        .expect("lock released");
    let behind_after_unlock = writer.recording_health(&session_input().session_key);

    // Nothing else is saved: only the injected clock moves.
    let mut health = behind_after_unlock;
    let mut intervals = 0;
    while health != RecordingHealth::Current && intervals < 2_000 {
        clock
            .advance(switchboard_session_events::BUSY_RECOVERY_PROBE_INTERVAL)
            .expect("advance");
        intervals += 1;
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        health = writer.recording_health(&session_input().session_key);
    }
    let saved_while_recovering = saved_kinds(&writer).await;
    let next = start_turn(&writer, "turn-2").await;

    assert_eq!(
        refused,
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Busy
        ))
    );
    assert_eq!(
        behind_after_unlock,
        RecordingHealth::Behind(RecordingBehindReason::Busy),
        "unlocking alone changes nothing the writer knows"
    );
    assert_eq!(
        health,
        RecordingHealth::Current,
        "the writer's own probe cleared the fault (after {intervals} intervals)"
    );
    assert_eq!(
        saved_while_recovering,
        [(1, "turnStarted".to_owned())],
        "the probe wrote nothing"
    );
    assert_eq!(next, Ok(vec![2]));
    stop.cancel();
}

/// The Reviewer's aged case: the last save waited past the recording budget, then failed
/// because the file was busy. Once the writer's own probe finds the file writable, nothing of
/// the session's is left unsaved in the writer, so it is not overdue and the next turn is
/// admitted without any other save first.
#[tokio::test]
async fn an_aged_save_that_failed_busy_leaves_no_overdue_session_once_an_idle_writer_recovers() {
    let folder = tempfile::tempdir().expect("temp folder");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (writer, task) = SessionLogWriter::with_store(
        SessionLogStore::open(&path).await.expect("open"),
        Arc::clone(&clock) as Arc<dyn RuntimeClock>,
        RecordingBudget::default(),
    );
    writer.run_startup_recovery().await.expect("repair");
    let session = session_input();
    let mut holder = other_connection(&path).await;
    // The save is queued while the writer's task has not started, and waits there past the
    // one-second recording budget.
    let aged_save = writer
        .submit_events(
            session.session_key.clone(),
            Some(session.clone()),
            vec![writer.new_event(SessionLogEventPayload::TurnStarted {
                turn_id: "turn-1".parse().expect("turn id"),
            })],
        )
        .expect("queued");
    clock.advance(Duration::from_secs(2)).expect("advance");
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut holder)
        .await
        .expect("other connection takes the write lock");
    let stop = CancellationToken::new();
    tokio::spawn(task.run(stop.clone()));
    let failed = aged_save.await.expect("answered").map(|_| ());
    sqlx::query("ROLLBACK")
        .execute(&mut holder)
        .await
        .expect("lock released");

    // Nothing else is saved: only the injected clock moves, until the probe clears Busy.
    let mut health = writer.recording_health(&session.session_key);
    let mut intervals = 0;
    while health == RecordingHealth::Behind(RecordingBehindReason::Busy) && intervals < 2_000 {
        clock
            .advance(switchboard_session_events::BUSY_RECOVERY_PROBE_INTERVAL)
            .expect("advance");
        intervals += 1;
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        health = writer.recording_health(&session.session_key);
    }
    let admission = writer.admit_new_turn(&session.session_key);
    let saved_while_recovering: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_events")
        .fetch_one(&mut holder)
        .await
        .expect("events counted directly");
    let next = start_turn(&writer, "turn-1").await;

    assert_eq!(
        failed,
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Busy
        ))
    );
    assert_eq!(
        admission,
        switchboard_session_events::NewTurnAdmission::Admitted,
        "after {intervals} probe intervals the recovered writer admits the next turn"
    );
    assert_eq!(saved_while_recovering, 0, "the probe saved nothing");
    assert_eq!(next, Ok(vec![1]));
    stop.cancel();
}

/// The Reviewer's late successful final save: a turn's start and end wait past the recording
/// budget, then commit. While they wait the session is overdue; once they are saved nothing of
/// the session's waits, so the idle session admits its next turn at once, and still does after
/// 120 idle seconds, with no other save first.
#[tokio::test]
async fn a_late_final_save_that_commits_leaves_the_idle_session_admitting_its_next_turn() {
    let folder = tempfile::tempdir().expect("temp folder");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (writer, task) = SessionLogWriter::with_store(
        SessionLogStore::open(&path).await.expect("open"),
        Arc::clone(&clock) as Arc<dyn RuntimeClock>,
        RecordingBudget::default(),
    );
    writer.run_startup_recovery().await.expect("repair");
    let session = session_input();
    let turn: switchboard_session_payloads::TurnId = "turn-1".parse().expect("turn id");
    // The whole turn is queued while the writer's task has not started, and waits there past
    // the one-second recording budget.
    let late_save = writer
        .submit_events(
            session.session_key.clone(),
            Some(session.clone()),
            vec![
                writer.new_event(SessionLogEventPayload::TurnStarted {
                    turn_id: turn.clone(),
                }),
                writer.new_event(SessionLogEventPayload::TurnEnded {
                    turn_id: turn,
                    outcome: switchboard_session_log::TurnEndOutcome::Ended,
                }),
            ],
        )
        .expect("queued");
    clock.advance(Duration::from_secs(2)).expect("advance");
    let while_waiting = writer.admit_new_turn(&session.session_key);
    let stop = CancellationToken::new();
    tokio::spawn(task.run(stop.clone()));
    let saved = late_save
        .await
        .expect("answered")
        .map(|committed| committed.durable_end());

    let right_after = writer.admit_new_turn(&session.session_key);
    clock.advance(Duration::from_secs(120)).expect("advance");
    let after_idle = writer.admit_new_turn(&session.session_key);
    let mut reader = other_connection(&path).await;
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_events")
        .fetch_one(&mut reader)
        .await
        .expect("events counted directly");
    let turn_state: String =
        sqlx::query_scalar("SELECT turn_state FROM session_turns WHERE turn_id = 'turn-1'")
            .fetch_one(&mut reader)
            .await
            .expect("the turn read directly");

    assert_eq!(
        while_waiting,
        switchboard_session_events::NewTurnAdmission::RefusedWhileBehind(
            RecordingBehindReason::Overdue
        ),
        "work still waiting past the budget holds the next turn"
    );
    assert_eq!(saved, Ok(Some(2)));
    assert_eq!(
        (events, turn_state.as_str()),
        (2, "ended"),
        "the late turn is saved whole and ended"
    );
    assert_eq!(
        right_after,
        switchboard_session_events::NewTurnAdmission::Admitted,
        "nothing of the session's waits once its last save is in"
    );
    assert_eq!(
        after_idle,
        switchboard_session_events::NewTurnAdmission::Admitted,
        "and the idle session stays admitting with no other save"
    );
    stop.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forced_save_stalled_past_the_a19_allowance_shows_as_behind_while_it_is_stalled() {
    let folder = tempfile::tempdir().expect("temp folder");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    type Gate = (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);
    let armed: Arc<std::sync::Mutex<Option<Gate>>> = Arc::default();
    let probe_gate = Arc::clone(&armed);
    let store = SessionLogStore::open(&path)
        .await
        .expect("open")
        .with_probe(Box::new(move |point| {
            if point == switchboard_session_log::SessionLogFaultPoint::BeforeCommit
                && let Some((entered, release)) = probe_gate.lock().expect("gate").take()
            {
                let _sent = entered.send(());
                let _released = release.recv();
            }
        }));
    let (writer, stop, clock) = running_writer_on_clock(store).await;
    start_turn(&writer, "turn-1").await.expect("first save");
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *armed.lock().expect("gate") = Some((entered_tx, release_rx));

    let stalled_save = tokio::spawn({
        let writer = Arc::clone(&writer);
        async move { start_turn(&writer, "turn-2").await }
    });
    tokio::task::spawn_blocking(move || entered_rx.recv())
        .await
        .expect("join")
        .expect("the save reached its commit");
    let when_held = writer.recording_health(&session_input().session_key);
    clock
        .advance(std::time::Duration::from_millis(300))
        .expect("advance");
    let while_stalled = writer.recording_health(&session_input().session_key);
    release_tx.send(()).expect("release the commit");
    let saved = stalled_save.await.expect("join");
    let after = writer.recording_health(&session_input().session_key);

    assert_eq!(when_held, RecordingHealth::Current);
    assert_eq!(
        while_stalled,
        RecordingHealth::Behind(RecordingBehindReason::Stalled),
        "a force in flight past 250 ms shows as behind before it ends"
    );
    assert_eq!(saved, Ok(vec![2]));
    assert_eq!(after, RecordingHealth::Current);
    stop.cancel();
}

/// A save that waited in the queue has not stalled: once its own force begins it is current
/// until that force itself passes A19's allowance. Queue time is the recording budget's
/// (`Overdue`), not a stall, so a clock that moves while work waits does not refuse a new turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_save_that_waited_in_the_queue_is_not_stalled_once_its_own_force_begins() {
    let folder = tempfile::tempdir().expect("temp folder");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(Some((entered_tx, release_rx)));
    let store = SessionLogStore::open(&path)
        .await
        .expect("open")
        .with_probe(Box::new(move |point| {
            if point == switchboard_session_log::SessionLogFaultPoint::BeforeCommit
                && let Some((entered, release)) = gate.lock().expect("gate").take()
            {
                let _sent = entered.send(());
                let _released = release.recv();
            }
        }));
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (writer, task) = SessionLogWriter::with_store(
        store,
        Arc::clone(&clock) as Arc<dyn RuntimeClock>,
        RecordingBudget::default(),
    );
    writer.run_startup_recovery().await.expect("repair");

    // The save is queued while the writer's task has not started, and waits there while the
    // clock moves past A19's allowance (still within the recording budget).
    let session = session_input();
    let queued_save = writer
        .submit_events(
            session.session_key.clone(),
            Some(session),
            vec![writer.new_event(SessionLogEventPayload::TurnStarted {
                turn_id: "turn-1".parse().expect("turn id"),
            })],
        )
        .expect("queued");
    clock
        .advance(std::time::Duration::from_millis(300))
        .expect("advance");
    let stop = CancellationToken::new();
    tokio::spawn(task.run(stop.clone()));
    tokio::task::spawn_blocking(move || entered_rx.recv())
        .await
        .expect("join")
        .expect("the queued save reached its own commit");
    let when_its_force_began = writer.recording_health(&session_input().session_key);
    release_tx.send(()).expect("release the commit");
    let saved = queued_save
        .await
        .expect("answered")
        .map(|committed| committed.durable_end());

    assert_eq!(
        when_its_force_began,
        RecordingHealth::Current,
        "waiting in the queue is not a stall"
    );
    assert_eq!(saved, Ok(Some(1)));
    stop.cancel();
}

/// The wrong build: a reader that answers an empty log when the log cannot be read.
fn events_or_empty<T>(read: Result<Vec<T>, SessionLogReadError>) -> Vec<T> {
    read.unwrap_or_default()
}

/// A WAL reader is never shut out by another connection's lock, so the reader fault here is a
/// saved event this Router cannot read: an encoding it does not know.
#[tokio::test]
async fn a_log_the_writer_cannot_read_is_answered_unavailable_never_as_an_empty_history() {
    let folder = tempfile::tempdir().expect("temp folder");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let (writer, stop) = running_writer(SessionLogStore::open(&path).await.expect("open")).await;
    start_turn(&writer, "turn-1").await.expect("first save");
    start_turn(&writer, "turn-2").await.expect("second save");
    let history = writer
        .head(&session_input().session_key)
        .await
        .expect("head")
        .expect("session log")
        .history_id;
    let mut other = other_connection(&path).await;
    sqlx::query("UPDATE session_events SET encoding = 'aLaterEncoding' WHERE event_number = 2")
        .execute(&mut other)
        .await
        .expect("the second event now names an encoding this Router does not read");

    let events = writer.events_after(&history, 0, 100).await;
    let cut = writer.durable_cut(&session_input().session_key, 0).await;
    let empty_success_build = events_or_empty(writer.events_after(&history, 0, 100).await);
    let left_as_it_was: Vec<(i64, String)> =
        sqlx::query_as("SELECT event_number, encoding FROM session_events ORDER BY event_number")
            .fetch_all(&mut other)
            .await
            .expect("rows read directly");

    assert_eq!(
        events.map(|events| events.len()),
        Err(SessionLogReadError::Unavailable(SessionLogTrouble::Damaged)),
        "a reader is told the log is unavailable, never an empty or shortened history"
    );
    assert_eq!(
        cut.map(|cut| cut.map(|cut| cut.events.len())),
        Err(SessionLogReadError::Unavailable(SessionLogTrouble::Damaged)),
        "the durable cut is unavailable too, never a cut without the unreadable event"
    );
    assert!(
        empty_success_build.is_empty(),
        "the empty-success reader answers an empty history where the log said unavailable"
    );
    assert_eq!(
        left_as_it_was,
        [
            (1, "plainJson".to_owned()),
            (2, "aLaterEncoding".to_owned())
        ],
        "reading changed nothing saved"
    );
    stop.cancel();
}

#[tokio::test]
async fn a_full_store_refuses_the_save_reports_full_and_keeps_every_earlier_event_readable() {
    let folder = tempfile::tempdir().expect("temp folder");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let mut store = SessionLogStore::open(&path).await.expect("open");
    let session = session_input();
    store.ensure_session(&session, 0).await.expect("session");
    let first_event = NewSessionLogEvent {
        event_id: SessionLogEventId::mint(store.ids(), 0),
        request_id: String::new(),
        payload: SessionLogEventPayload::TurnStarted {
            turn_id: "turn-1".parse().expect("turn id"),
        },
        context: SessionLogEventContext::default(),
    };
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: session.session_key.clone(),
                events: vec![first_event],
            }],
            0,
        )
        .await
        .expect("first save");
    // The cap is the file's size now: any save that needs another page meets a full store.
    store.cap_file_pages(1).await.expect("cap the file");
    let (writer, stop) = running_writer(store).await;

    let large = writer
        .commit_events(
            session.session_key.clone(),
            None,
            vec![writer.new_event(SessionLogEventPayload::ItemFinished {
                item: long_reply(&"a reply longer than the capped file ".repeat(4096)),
            })],
        )
        .await;
    let health = writer.recording_health(&session.session_key);
    let readable = saved_kinds(&writer).await;

    assert_eq!(
        large,
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Full
        ))
    );
    assert_eq!(health, RecordingHealth::Behind(RecordingBehindReason::Full));
    assert_eq!(
        readable,
        [
            (1, "turnStarted".to_owned()),
            // The startup repair closed the turn the earlier run left open.
            (2, "turnInterrupted".to_owned())
        ],
        "every earlier event is still read and the refused one never is"
    );
    stop.cancel();
}

#[tokio::test]
async fn a_file_that_is_not_a_database_is_refused_as_damaged_and_left_as_it_was() {
    let folder = tempfile::tempdir().expect("temp folder");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let not_a_database = "these bytes are not a SQLite database\n".repeat(128);
    std::fs::write(&path, &not_a_database).expect("write the file");

    let opened = SessionLogWriter::open(&path, clock(), RecordingBudget::default()).await;

    let trouble = opened.err().map(|error| error.trouble());
    assert_eq!(trouble, Some(SessionLogTrouble::Damaged));
    assert_eq!(
        std::fs::read_to_string(&path).expect("the file is still there"),
        not_a_database,
        "nothing was deleted or replaced"
    );
}
