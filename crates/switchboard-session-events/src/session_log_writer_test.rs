use router_clock::ClockNow as _;
use std::time::Duration;

use router_clock::ManualClock;
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey, TurnState};
use tokio_util::sync::CancellationToken;

use super::*;

#[path = "session_log_capture_test.rs"]
mod position_capture;
#[path = "session_log_reconciliation_test.rs"]
mod reconciliation;
#[path = "session_log_reads_test.rs"]
mod saved_reads;

fn session_input(name: &str) -> SessionLogSessionInput {
    SessionLogSessionInput {
        session_key: SessionLogKey::new(name),
        agent_kind: None,
        agent_session_id: None,
    }
}

fn turn_started(writer: &SessionLogWriter, turn: &str) -> NewSessionLogEvent {
    writer.new_event(SessionLogEventPayload::TurnStarted {
        turn_id: turn.parse().expect("turn id"),
    })
}

async fn open(
    folder: &std::path::Path,
    clock: Arc<ManualClock>,
) -> (Arc<SessionLogWriter>, SessionLogWriterTask) {
    SessionLogWriter::open(
        &folder.join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        clock,
        RecordingBudget {
            behind_after: Duration::from_millis(500),
        },
    )
    .await
    .expect("open writer")
}

fn manual_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH))
}

#[tokio::test]
async fn closing_the_last_writer_releases_the_file_before_it_returns() {
    let folder = tempfile::tempdir().expect("temp folder");
    let path = folder
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    let session = session_input("closing");
    let (writer, task) = open(folder.path(), manual_clock()).await;
    writer.run_startup_recovery().await.expect("repair");
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    let save = |writer: &Arc<SessionLogWriter>, turn: usize| {
        let (writer, session) = (Arc::clone(writer), session.clone());
        async move {
            writer
                .commit_events(
                    session.session_key.clone(),
                    Some(session),
                    vec![turn_started(&writer, &format!("turn-{turn}"))],
                )
                .await
        }
    };
    for turn in 0..20 {
        save(&writer, turn).await.expect("saved");
    }

    // A writer still held elsewhere is left open, and keeps saving.
    let elsewhere = Arc::clone(&writer);
    Arc::clone(&writer)
        .close_when_last()
        .await
        .expect("left open");
    save(&elsewhere, 20)
        .await
        .expect("a writer held elsewhere is not closed");
    drop(elsewhere);
    stop.cancel();
    running.await.expect("writer stopped");

    // The last handle: the close is waited for, its closing checkpoint included.
    writer.close_when_last().await.expect("closed");

    let wal = folder.path().join(format!(
        "{}-wal",
        switchboard_session_log::SESSION_LOG_FILE_NAME
    ));
    assert!(
        !wal.exists(),
        "the closing checkpoint finished before the close returned"
    );
    let mut next_run = <sqlx::SqliteConnection as sqlx::Connection>::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&path)
            .busy_timeout(Duration::ZERO),
    )
    .await
    .expect("connect");
    sqlx::query("BEGIN EXCLUSIVE")
        .execute(&mut next_run)
        .await
        .expect("the next run takes the whole file at once, waiting on nothing");
}

#[tokio::test]
async fn readers_are_refused_and_saves_wait_until_startup_repair_closes_the_earlier_run() {
    let folder = tempfile::tempdir().expect("temp folder");
    let session = session_input("restart");
    {
        let (writer, task) = open(folder.path(), manual_clock()).await;
        writer.run_startup_recovery().await.expect("first start");
        let stop = CancellationToken::new();
        let running = tokio::spawn(task.run(stop.clone()));
        writer
            .commit_events(
                session.session_key.clone(),
                Some(session.clone()),
                vec![turn_started(&writer, "turn-1")],
            )
            .await
            .expect("open turn saved");
        stop.cancel();
        running.await.expect("writer stopped");
        writer.close_when_last().await.expect("close first writer");
    }
    let (writer, task) = open(folder.path(), manual_clock()).await;
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));

    let early_read = writer.head(&session.session_key).await;
    let early_health = writer.recording_health(&session.session_key);
    let queued = writer
        .submit_events(
            session.session_key.clone(),
            None,
            vec![turn_started(&writer, "turn-2")],
        )
        .expect("queued");
    let report = writer.run_startup_recovery().await.expect("repair");
    let saved = queued.await.expect("answered").expect("saved after repair");
    let head = writer
        .head(&session.session_key)
        .await
        .expect("head")
        .expect("session log");
    let turns = writer
        .events_after(&head.history_id, 0, 10)
        .await
        .expect("events");

    assert_eq!(early_read, Err(SessionLogReadError::Recovering));
    assert_eq!(
        early_health,
        RecordingHealth::Behind(RecordingBehindReason::Recovering)
    );
    assert_eq!((report.turns, report.items, report.waits), (1, 0, 0));
    assert_eq!(
        saved.events.first().map(|event| event.event_number),
        Some(3)
    );
    assert_eq!(
        turns
            .iter()
            .map(|event| event.record.payload.kind())
            .collect::<Vec<_>>(),
        ["turnStarted", "turnInterrupted", "turnStarted"],
        "the repair is numbered before anything saved after the restart"
    );
    assert_eq!(TurnState::Open.as_stored(), "open");
    stop.cancel();
    running.await.expect("writer stopped");
}

/// Overdue is the session's own work still waiting in the writer past the budget: it shows
/// while that work waits, on that session only, and ends when the work is saved, with no
/// other save after it.
#[tokio::test]
async fn work_waiting_past_the_budget_marks_its_session_behind_until_that_work_is_saved() {
    let folder = tempfile::tempdir().expect("temp folder");
    let clock = manual_clock();
    let (writer, task) = open(folder.path(), Arc::clone(&clock)).await;
    writer.run_startup_recovery().await.expect("repair");
    let late = session_input("late");
    let other = session_input("other");
    let late_receipt = writer
        .submit_events(
            late.session_key.clone(),
            Some(late.clone()),
            vec![turn_started(&writer, "turn-1")],
        )
        .expect("queued");
    let within_budget = writer.recording_health(&late.session_key);
    // The writer is not running yet: the queued save ages past the 500 ms budget.
    clock.advance(Duration::from_millis(800)).expect("advance");
    let while_waiting = writer.recording_health(&late.session_key);
    let untouched = writer.recording_health(&other.session_key);
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    let saved = late_receipt
        .await
        .expect("answered")
        .map(|committed| committed.durable_end());

    let once_saved = writer.recording_health(&late.session_key);

    assert_eq!(within_budget, RecordingHealth::Current);
    assert_eq!(
        while_waiting,
        RecordingHealth::Behind(RecordingBehindReason::Overdue),
        "the session's own work waits past the budget"
    );
    assert_eq!(untouched, RecordingHealth::Current);
    assert_eq!(saved, Ok(Some(1)));
    assert_eq!(
        once_saved,
        RecordingHealth::Current,
        "the late work is saved and nothing of the session's waits"
    );
    stop.cancel();
    running.await.expect("writer stopped");
}

fn new_turn(store: &SessionLogStore, turn: &str) -> NewSessionLogEvent {
    NewSessionLogEvent {
        event_id: SessionLogEventId::mint(store.ids(), 0),
        request_id: String::new(),
        payload: SessionLogEventPayload::TurnStarted {
            turn_id: turn.parse().expect("turn id"),
        },
        context: SessionLogEventContext::default(),
    }
}

fn events_request(session: &SessionLogKey, events: Vec<NewSessionLogEvent>) -> WriterRequest {
    WriterRequest::Events {
        session: session.clone(),
        ensure: None,
        registration: None,
        events,
        queued_at: manual_clock().monotonic_now(),
        extra_queued_at: Vec::new(),
        live_at_event_count: Vec::new(),
        reply: oneshot::channel().0,
    }
}

#[tokio::test]
async fn an_uncertain_commit_is_settled_by_the_exact_event_ids_and_nothing_is_confirmed_twice() {
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = SessionLogStore::open(
        &folder
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
    )
    .await
    .expect("open");
    let session = session_input("uncertain");
    let history = store
        .ensure_session(&session, 0)
        .await
        .expect("session")
        .history_id;
    let landed = vec![new_turn(&store, "turn-1"), new_turn(&store, "turn-2")];
    let not_landed = vec![new_turn(&store, "turn-3")];
    // The group's commit reached the file, but its answer was lost: the writer sees the commit
    // as uncertain.
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: session.session_key.clone(),
                events: landed.clone(),
            }],
            0,
        )
        .await
        .expect("the commit landed");
    let group = vec![
        events_request(&session.session_key, landed.clone()),
        events_request(&session.session_key, not_landed.clone()),
        WriterRequest::Draft {
            input: DraftRowInput {
                session_key: session.session_key.clone(),
                history_id: history.clone(),
                item_id: "reply".parse().expect("item id"),
                part: switchboard_session_log::DraftPart::Text,
                attempt: 1,
                revision: 1,
                extends_revision: 0,
                layout: switchboard_session_log::DraftLayout::Replace,
                text: "words".to_owned(),
                captured_at_ms: 0,
            },
            queued_at: manual_clock().monotonic_now(),
            reply: oneshot::channel().0,
        },
    ];
    let lost_answer = SessionLogStoreError::Store {
        trouble: SessionLogTrouble::Io,
        source: sqlx::Error::Io(std::io::Error::other("the forced commit's answer was lost")),
    };

    let live = session_log_live::SessionLogLive::default();
    let settled = match reconcile_uncertain(&mut store, &group, lost_answer, &live).await {
        GroupFailure::Reconciled { trouble, landed } => Some((trouble, landed)),
        GroupFailure::NotSaved(_) => None,
    };
    // Retrying the settled member's exact events numbers nothing again; the unsettled one is
    // saved once, after them.
    let retried = store
        .commit_group(
            &[
                SessionLogGroupMember::Events {
                    session_key: session.session_key.clone(),
                    events: landed.clone(),
                },
                SessionLogGroupMember::Events {
                    session_key: session.session_key.clone(),
                    events: not_landed.clone(),
                },
            ],
            0,
        )
        .await
        .expect("retry saved");
    let numbered = store
        .events_after(&history, 0, 10)
        .await
        .expect("events")
        .into_iter()
        .map(|event| (event.event_id, event.event_number))
        .collect::<Vec<_>>();

    assert_eq!(
        settled,
        Some((
            SessionLogTrouble::Io,
            vec![
                Some(SessionLogMemberOutcome::EventsSaved {
                    history_id: history.clone(),
                    events: vec![
                        SavedSessionLogEvent {
                            event_id: landed[0].event_id.clone(),
                            event_number: 1,
                        },
                        SavedSessionLogEvent {
                            event_id: landed[1].event_id.clone(),
                            event_number: 2,
                        },
                    ],
                }),
                None,
                None,
            ]
        )),
        "the landed member is answered with its exact numbers; the rest are answered not saved"
    );
    assert_eq!(
        retried,
        [
            // The landed turn is already open, so its retry is refused before any number.
            SessionLogMemberOutcome::EventsRefused(SessionLogEventRefusal::TurnAlreadyStarted),
            SessionLogMemberOutcome::EventsSaved {
                history_id: history.clone(),
                events: vec![SavedSessionLogEvent {
                    event_id: not_landed[0].event_id.clone(),
                    event_number: 3,
                }],
            },
        ]
    );
    assert_eq!(
        numbered,
        [
            (landed[0].event_id.clone(), 1),
            (landed[1].event_id.clone(), 2),
            (not_landed[0].event_id.clone(), 3),
        ],
        "every event is numbered exactly once"
    );
}

#[tokio::test]
async fn a_failed_force_blocks_other_sessions_until_busy_is_published() {
    use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};

    let folder = tempfile::tempdir().expect("temp folder");
    let clock = manual_clock();
    let (writer, mut task) = open(folder.path(), clock.clone()).await;
    writer.run_startup_recovery().await.expect("repair");
    let session = session_input("writing");
    let other = session_input("idle").session_key;
    let path = folder
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    let mut holder = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(path))
        .await
        .expect("second connection");
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut holder)
        .await
        .expect("lock log");
    let receipt = writer
        .submit_events(
            session.session_key.clone(),
            Some(session),
            vec![turn_started(&writer, "turn")],
        )
        .expect("submitted");
    let group = vec![task.requests.try_recv().expect("request")];

    let (force, result) = task.try_force(&group).await;
    // Inspect exactly between the failed transaction and publication, outside the group.
    clock
        .advance(crate::FORCE_STALL_ALLOWANCE + Duration::from_millis(1))
        .expect("stall");
    assert_eq!(
        writer.recording_health(&other),
        RecordingHealth::Behind(RecordingBehindReason::Stalled)
    );
    task.complete_group(group, force, result);
    assert_eq!(
        writer.recording_health(&other),
        RecordingHealth::Behind(RecordingBehindReason::Busy)
    );
    assert!(writer.health_state().is_idle());
    assert!(receipt.await.expect("answered").is_err());
}

#[tokio::test]
async fn requests_waiting_together_are_forced_as_one_group_in_arrival_order() {
    let folder = tempfile::tempdir().expect("temp folder");
    let (writer, task) = open(folder.path(), manual_clock()).await;
    writer.run_startup_recovery().await.expect("repair");
    let session = session_input("group");
    let receipts = (1..=3)
        .map(|index| {
            writer
                .submit_events(
                    session.session_key.clone(),
                    Some(session.clone()),
                    vec![turn_started(&writer, &format!("turn-{index}"))],
                )
                .expect("queued")
        })
        .collect::<Vec<_>>();
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));

    let mut numbers = Vec::new();
    for receipt in receipts {
        let saved = receipt.await.expect("answered").expect("saved");
        numbers.extend(saved.events.iter().map(|event| event.event_number));
    }

    assert_eq!(numbers, [1, 2, 3]);
    stop.cancel();
    running.await.expect("writer stopped");
}

#[path = "session_log_isolation_test.rs"]
mod isolation;

fn placed_item(writer: &SessionLogWriter, order: u64) -> NewSessionLogEvent {
    use switchboard_session_payloads::{
        AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder,
    };

    writer.new_event(SessionLogEventPayload::ItemFinished {
        item: Item {
            id: "cannot-fit".parse().unwrap(),
            turn: None,
            order: ItemOrder::from(order),
            first_seen_at_ms: FirstSeenAtMs::try_from(1_000).unwrap(),
            body: ItemBody::Assistant {
                group: GroupPlace {
                    id: "group".parse().unwrap(),
                    order: ItemOrder::from(1_u64),
                },
                body: AssistantBody::Message {
                    text: BoundedText::whole("unwritable"),
                },
            },
        },
    })
}

#[tokio::test]
async fn writer_backlog_one_unwritable_row_does_not_lose_other_sessions() {
    let root = tempfile::tempdir().unwrap();
    let clock = manual_clock();
    let (writer, task) = open(root.path(), clock.clone()).await;
    writer.run_startup_recovery().await.unwrap();
    let good = session_input("good");
    let bad = session_input("bad");
    writer.ensure_session(&bad).await.unwrap();
    // The item can be represented in memory, but SQLite's signed place cannot hold it.
    let impossible = placed_item(&writer, u64::MAX);
    let first = turn_started(&writer, "first");
    let second = turn_started(&writer, "second");
    // The driver's unanswered-work reservation remains while the bad row awaits retry.
    let waiting = writer.reserve_pending_work(bad.session_key.clone());
    let before = writer
        .submit_events(
            good.session_key.clone(),
            Some(good.clone()),
            vec![first.clone()],
        )
        .unwrap();
    let broken = writer
        .submit_events(bad.session_key.clone(), None, vec![impossible.clone()])
        .unwrap();
    let after = writer
        .submit_events(good.session_key.clone(), None, vec![second.clone()])
        .unwrap();
    clock.advance(Duration::from_secs(2)).unwrap();
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));

    let unsaved = Err(SessionLogCommitFailure::NotSaved(
        RecordingBehindReason::Damaged,
    ));
    assert_eq!(broken.await.unwrap(), unsaved);
    assert_eq!(before.await.unwrap().unwrap().durable_end(), Some(1));
    assert_eq!(after.await.unwrap().unwrap().durable_end(), Some(2));
    assert_eq!(
        writer.recording_health(&bad.session_key),
        RecordingHealth::Behind(RecordingBehindReason::Damaged)
    );
    assert_eq!(
        writer.recording_health(&good.session_key),
        RecordingHealth::Current
    );
    let cut = writer
        .durable_cut(&good.session_key, 0)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        cut.events
            .into_iter()
            .map(|event| (event.event_id, event.record.payload))
            .collect::<Vec<_>>(),
        [
            (first.event_id, first.payload),
            (second.event_id, second.payload)
        ]
    );
    assert_eq!(
        writer
            .commit_events(bad.session_key.clone(), None, vec![impossible])
            .await,
        unsaved
    );
    assert!(
        writer
            .durable_cut(&bad.session_key, 0)
            .await
            .unwrap()
            .unwrap()
            .events
            .is_empty()
    );
    drop(waiting);
    assert_eq!(
        writer.admit_new_turn(&bad.session_key),
        NewTurnAdmission::Admitted
    );
    stop.cancel();
    running.await.unwrap();
}

#[tokio::test]
async fn writer_backlog_ten_thousand_requests_are_accepted_and_saved_in_order() {
    let root = tempfile::tempdir().unwrap();
    let (writer, task) = open(root.path(), manual_clock()).await;
    writer.run_startup_recovery().await.unwrap();
    let session = session_input("backlog");
    writer.ensure_session(&session).await.unwrap();
    let mut queued = Vec::new();
    for number in 1_u64..=10_000 {
        let event = turn_started(&writer, &format!("turn-{number}"));
        let receipt = writer
            .submit_events(session.session_key.clone(), None, vec![event.clone()])
            .unwrap_or_else(|reason| panic!("writer refused waiting request {number}: {reason}"));
        queued.push((number, event, receipt));
    }
    assert_eq!(writer.queued_requests_for_test(), 10_000);

    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    let mut expected = Vec::new();
    for (number, event, receipt) in queued {
        let committed = receipt.await.unwrap().unwrap();
        assert_eq!(committed.durable_end(), Some(number));
        expected.push((number, event.event_id, event.payload));
    }
    assert_eq!(writer.queued_requests_for_test(), 0);
    let cut = writer
        .durable_cut(&session.session_key, 0)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cut.durable_end, 10_000);
    assert_eq!(
        cut.events
            .into_iter()
            .map(|event| (event.event_number, event.event_id, event.record.payload))
            .collect::<Vec<_>>(),
        expected
    );
    assert!(writer.is_idle());
    stop.cancel();
    running.await.unwrap();
}
