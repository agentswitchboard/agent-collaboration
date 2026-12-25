use std::time::Duration;

use router_clock::ManualClock;
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey, TurnState};
use tokio_util::sync::CancellationToken;

use super::*;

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

    let settled = match reconcile_uncertain(&mut store, &group, lost_answer).await {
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

#[derive(Clone, Default)]
struct AccessEvents(Arc<Mutex<Vec<(tracing::Level, String)>>>);

impl tracing::Subscriber for AccessEvents {
    fn enabled(&self, meta: &tracing::Metadata<'_>) -> bool {
        meta.target() == "session_access"
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::Id {
        tracing::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::Id, _: &tracing::Id) {}
    fn enter(&self, _: &tracing::Id) {}
    fn exit(&self, _: &tracing::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut fields = Vec::new();
        event.record(
            &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                fields.push(format!("{}={value:?}", field.name()));
            },
        );
        self.0
            .lock()
            .expect("capture")
            .push((*event.metadata().level(), fields.join(" ")));
    }
}

#[tokio::test]
async fn row_fault_only_blocks_the_failed_session_until_its_next_event_save() {
    use sqlx::Connection;
    let folder = tempfile::tempdir().expect("temp folder");
    let (writer, task) = open(folder.path(), manual_clock()).await;
    writer.run_startup_recovery().await.expect("repair");
    let logs = AccessEvents::default();
    let _capture = tracing::subscriber::set_default(logs.clone());
    let bad = session_input("bad");
    let head = writer.ensure_session(&bad).await.expect("header");
    let mut raw = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(
            folder
                .path()
                .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        ),
    )
    .await
    .expect("connection");
    sqlx::query("UPDATE session_histories SET newest_event_number = -1")
        .execute(&mut raw)
        .await
        .expect("invalid count");

    let mut replies = Vec::new();
    for name in ["first", "bad", "last"] {
        let input = session_input(name);
        let reply = writer
            .submit_events(
                input.session_key.clone(),
                Some(input.clone()),
                vec![turn_started(&writer, "one")],
            )
            .expect("queue");
        replies.push((input.session_key, reply));
    }
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    for (key, reply) in replies {
        let result = reply.await.expect("reply");
        if key == bad.session_key {
            assert_eq!(
                result,
                Err(SessionLogCommitFailure::NotSaved(
                    RecordingBehindReason::Damaged
                ))
            );
            assert_eq!(
                writer.admit_new_turn(&key),
                NewTurnAdmission::RefusedWhileBehind(RecordingBehindReason::Damaged)
            );
            assert!(
                writer
                    .events_after(&head.history_id, 0, 10)
                    .await
                    .expect("lost batch")
                    .is_empty()
            );
        } else {
            let saved = result.expect("neighbour saved");
            assert_eq!(writer.admit_new_turn(&key), NewTurnAdmission::Admitted);
            let events = writer
                .events_after(&saved.history_id, 0, 10)
                .await
                .expect("history");
            assert_eq!(events.len(), 1);
            assert_eq!(events.first().map(|e| e.event_number), Some(1));
        }
    }

    assert_eq!(
        writer
            .commit_events(
                bad.session_key.clone(),
                None,
                vec![turn_started(&writer, "still-broken")]
            )
            .await,
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Damaged
        ))
    );
    sqlx::query("UPDATE session_histories SET newest_event_number = 0 WHERE history_id = ?")
        .bind(head.history_id.as_str())
        .execute(&mut raw)
        .await
        .expect("restore count");
    writer
        .commit_events(bad.session_key.clone(), None, Vec::new())
        .await
        .expect("empty save");
    assert!(writer.recording_health(&bad.session_key).is_behind());
    let saved = writer
        .commit_events(
            bad.session_key.clone(),
            None,
            vec![turn_started(&writer, "two")],
        )
        .await
        .expect("recover");
    assert_eq!(saved.durable_end(), Some(1));
    assert_eq!(
        writer.admit_new_turn(&bad.session_key),
        NewTurnAdmission::Admitted
    );
    stop.cancel();
    running.await.expect("stop");
    let entries = logs.0.lock().expect("capture");
    assert_eq!(
        entries.iter().map(|(level, _)| *level).collect::<Vec<_>>(),
        [tracing::Level::WARN, tracing::Level::INFO]
    );
    for (_, fields) in entries.iter() {
        assert!(
            fields.contains("session_id=\"bad\"") && fields.contains("reason=Damaged"),
            "{fields}"
        );
        assert!(!fields.contains("still-broken"));
    }
}

#[tokio::test]
async fn row_fault_missing_history_keeps_the_prompt_unclaimed_and_blocks_only_its_session() {
    check_failed_pause(true).await;
}

#[tokio::test]
async fn row_fault_successful_save_cannot_unblock_an_unpaused_prompt_after_restart() {
    check_failed_pause(false).await;
}

async fn check_failed_pause(missing_history: bool) {
    use sqlx::Connection;
    let folder = tempfile::tempdir().expect("folder");
    let (writer, task) = open(folder.path(), manual_clock()).await;
    let logs = AccessEvents::default();
    let _capture = tracing::subscriber::set_default(logs.clone());
    let bad = session_input("broken");
    let good = session_input("good");
    let mut raw = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(
            folder
                .path()
                .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        ),
    )
    .await
    .expect("connection");
    for input in [&bad, &good] {
        let mut store = writer.store.lock().await;
        use switchboard_session_log::{
            AdmittedPart, AdmittedPrompt, CommandEvent, CommandReceipt, PromptVerb,
            QueuedAuthority, ReceiptAction, WaitingState,
        };
        store.ensure_session(input, 1).await.expect("session");
        let sender = "019f0000-0000-7000-8000-0000000000aa";
        let event = writer.new_command_event(
            &store.ids().mint_text(1),
            SessionLogEventPayload::Command {
                command: CommandEvent::Queued {
                    receipt: CommandReceipt {
                        sender: sender.parse().expect("sender"),
                        content_sha256: "a".repeat(64).parse().expect("digest"),
                        action: ReceiptAction::Prompt {
                            prompt: AdmittedPrompt {
                                verb: PromptVerb::Queue,
                                model: None,
                                mode: None,
                                parts: vec![AdmittedPart::Text {
                                    text: "private prompt".into(),
                                }],
                                display_alias: None,
                                sender_sequence: None,
                                expires_at_ms: u64::MAX,
                            },
                        },
                    },
                    queue_order: 1,
                    state: WaitingState::Queued,
                    authority: QueuedAuthority {
                        person_id: sender.parse().expect("sender"),
                        ticket: None,
                        workspaces: Vec::new(),
                    },
                },
            },
        );
        let outcomes = store
            .commit_group(
                &[SessionLogGroupMember::Events {
                    session_key: input.session_key.clone(),
                    events: vec![event],
                }],
                1,
            )
            .await
            .expect("queue");
        assert!(matches!(
            outcomes.as_slice(),
            [SessionLogMemberOutcome::EventsSaved { .. }]
        ));
    }
    if missing_history {
        sqlx::query(
            "UPDATE session_headers SET current_history_id='absent' WHERE session_key='broken'",
        )
        .execute(&mut raw)
        .await
        .expect("missing history");
    } else {
        sqlx::raw_sql(
            "CREATE TRIGGER refuse_pause BEFORE UPDATE ON session_waiting_prompts
             WHEN OLD.session_log_id = (SELECT session_log_id FROM session_headers WHERE session_key = 'broken')
             BEGIN SELECT RAISE(ABORT,'cannot pause'); END",
        )
        .execute(&mut raw)
        .await
        .expect("refuse one pause");
    }
    let report = writer
        .run_startup_recovery()
        .await
        .expect("ready despite header");
    assert_eq!(report.paused_sessions, 1);
    let row_id: String =
        sqlx::query_scalar("SELECT session_log_id FROM session_headers WHERE session_key='broken'")
            .fetch_one(&mut raw)
            .await
            .expect("original header id");
    let warnings = logs.0.lock().expect("capture").clone();
    assert_eq!(
        warnings
            .iter()
            .filter(|(level, fields)| *level == tracing::Level::WARN
                && fields.contains("session_headers")
                && fields.contains(&row_id)
                && fields.contains(if missing_history {
                    "missing current history"
                } else {
                    "constraint"
                }))
            .count(),
        1
    );
    assert_eq!(
        writer.admit_new_turn(&bad.session_key),
        NewTurnAdmission::RefusedWhileBehind(RecordingBehindReason::Damaged)
    );
    assert_eq!(
        writer.admit_new_turn(&good.session_key),
        NewTurnAdmission::Admitted
    );
    assert!(
        warnings
            .iter()
            .all(|(_, fields)| !fields.contains("private prompt"))
    );
    if !missing_history {
        let (request, reply) = super::events_request(
            bad.session_key.clone(),
            None,
            None,
            vec![turn_started(&writer, "other-save")],
            writer.clock.monotonic_now(),
        );
        task.force_group(vec![request]).await;
        assert_eq!(
            reply.await.expect("reply").expect("save").durable_end(),
            Some(2)
        );
        assert_eq!(
            writer.admit_new_turn(&bad.session_key),
            NewTurnAdmission::RefusedWhileBehind(RecordingBehindReason::Damaged)
        );
    }
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT session_key, paused FROM session_waiting_prompts JOIN session_headers USING(session_log_id) ORDER BY session_key",
    )
        .fetch_all(&mut raw).await.expect("prompt rows");
    assert_eq!(rows, [("broken".to_owned(), 0), ("good".to_owned(), 1)]);
}
