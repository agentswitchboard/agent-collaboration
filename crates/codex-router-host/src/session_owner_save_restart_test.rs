//! A second stop request with one submitted save and more waiting behind it.
use super::*;
use std::path::PathBuf;
use std::time::Duration;
use switchboard_session_log::StoredSessionLogEvent;

const CHILD: &str = "ROUTER_HELD_PUBLICATION_CHILD";
const STOPPED_WITH_BACKLOG: i32 = 73;
const SAVED: usize = 4;
const OFFERED: usize = 100;

#[derive(serde::Serialize, serde::Deserialize)]
struct BeforeStop {
    path: PathBuf,
    target: SessionRef,
    operation: String,
    turn: String,
    prefix: Vec<(u64, String, SessionLogEventPayload)>,
}

fn event_identity(event: &StoredSessionLogEvent) -> (u64, String, SessionLogEventPayload) {
    (
        event.event_number,
        event.event_id.as_str().to_owned(),
        event.record.payload.clone(),
    )
}

async fn stop_with_backlog(root: PathBuf) -> ! {
    use tracing_subscriber::layer::SubscriberExt;
    let (sender, mut lines) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(RecordEvents(sender)));
    let (mut setup, log, gate) = load_with_writer_gate(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let events = setup.script.run_events(incarnation).unwrap();
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let (input, mut caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    for index in 0..SAVED {
        events.send(answer_item(&input, index)).await.unwrap();
    }
    script::replay_after_stream_marker(&setup.hub, &board, &events, input.generation).await;
    let prefix = log.durable_cut(&key, 0).await.unwrap().unwrap().events;
    assert_eq!(prefix.len(), 1 + SAVED);
    let mut saved = prefix.iter().map(|event| &event.record.payload);
    assert!(
        matches!(saved.next(), Some(SessionLogEventPayload::TurnStarted { turn_id })
        if turn_id.as_str() == input.turn.0.to_string())
    );
    for index in 0..SAVED {
        let Some(SessionLogEventPayload::ItemFinished { item }) = saved.next() else {
            panic!("missing finished item {index}");
        };
        assert!(
            matches!(&item.body, switchboard_session_payloads::ItemBody::Assistant {
            body: switchboard_session_payloads::AssistantBody::Message { text }, ..
        } if text.text() == format!("answer-{index}"))
        );
    }
    // Establish that the prefix has settled before blocking the writer.
    mailbox_barrier(&owner, &input).await;
    wait_for_settled_publications(&owner).await;
    let held = gate.hold();
    let (inbox, _) = setup.hub.owner_inbox(board.clone(), NonZeroUsize::MIN);
    // Queue one item at the writer before the rest can coalesce with it.
    // The staging lock is released only after submission to the writer.
    let staging = setup.hub.hold_history_for_test(board.clone()).await;
    let checkpoint = setup.fixture.clock.wait_checkpoint();
    events.send(answer_item(&input, SAVED)).await.unwrap();
    mailbox_barrier(&owner, &input).await;
    let due = router_clock::ClockInstant::ZERO.after(Duration::from_secs(10));
    within_steps(250_000, "first held publication reached staging", async {
        while setup
            .fixture
            .clock
            .active_waits()
            .iter()
            .filter(|wait| {
                wait.id >= checkpoint && wait.deadline == due && wait.first_polled_at.is_some()
            })
            .count()
            < 2
        {
            tokio::task::yield_now().await;
        }
    })
    .await;
    drop(staging);
    drop(setup.hub.hold_history_for_test(board).await);
    wait_for_writer_backlog(&log).await;
    for index in SAVED + 1..OFFERED {
        events.send(answer_item(&input, index)).await.unwrap();
    }
    mailbox_barrier(&owner, &input).await;
    wait_for_writer_backlog(&log).await;
    let stop_now = CancellationToken::new();
    let mut shutdown = Box::pin(setup.door.shutdown_with_stop_now(&stop_now));
    assert!(futures_util::poll!(&mut shutdown).is_pending());
    setup
        .fixture
        .clock
        .advance(Duration::from_millis(9_999))
        .unwrap();
    assert!(futures_util::poll!(&mut shutdown).is_pending());
    assert!(!setup.door.intake_ended_token_for_test().is_cancelled());
    assert!(!setup.door.shutdown_token_for_test().is_cancelled());
    assert!(
        lines.try_recv().is_err(),
        "no warning before the reply budget expires"
    );
    script::assert_pending(&mut caller.terminal);
    setup
        .fixture
        .clock
        .advance(Duration::from_millis(1))
        .unwrap();
    assert!(
        futures_util::poll!(&mut shutdown).is_pending(),
        "the submitted save must still be joined"
    );
    assert!(setup.door.intake_ended_token_for_test().is_cancelled());
    assert!(!setup.door.shutdown_token_for_test().is_cancelled());
    assert!(inbox.is_incarnation_current(incarnation.0));
    assert!(
        lines.try_recv().is_err(),
        "ending intake must not report lost saves"
    );
    stop_now.cancel();
    within_steps(250_000, "second request ends the save wait", async {
        while !setup.door.shutdown_token_for_test().is_cancelled() {
            assert!(futures_util::poll!(&mut shutdown).is_pending());
            tokio::task::yield_now().await;
        }
    })
    .await;
    let warnings = std::iter::from_fn(|| lines.try_recv().ok())
        .filter(|(_, fields)| fields.contains("session stopped with unsaved records"))
        .collect::<Vec<_>>();
    let [(level, fields)] = warnings.as_slice() else {
        panic!("expected one stop warning, got {warnings:?}");
    };
    assert_eq!(*level, tracing::Level::WARN);
    assert!(
        fields.contains(&format!("session_id={SCRIPTED_SESSION:?} ")),
        "{fields}"
    );
    assert!(
        fields.contains(&format!("waiting_publications={} ", OFFERED - SAVED)),
        "{fields}"
    );
    assert!(fields.contains("oldest_unsaved_ms=10000 "), "{fields}");
    assert!(fields.contains("refused_publications=0 "), "{fields}");
    assert_eq!(
        log.durable_cut(&key, 0).await.unwrap().unwrap().events,
        prefix
    );
    within_steps(
        250_000,
        "shutdown closes the inbox while the writer is paused",
        async {
            while inbox.is_incarnation_current(incarnation.0) {
                tokio::task::yield_now().await;
            }
        },
    )
    .await;
    drop(held);
    within_steps(
        250_000,
        "stop after writer release at the same instant",
        shutdown,
    )
    .await;
    gate.finish().await;
    assert!(
        std::iter::from_fn(|| lines.try_recv().ok())
            .all(|(_, fields)| !fields.contains("session stopped with unsaved records"))
    );
    let after = log.durable_cut(&key, 0).await.unwrap().unwrap().events;
    let (submitted, retained) = after.split_last().unwrap();
    assert_eq!(retained, prefix.as_slice());
    assert!(matches!(&submitted.record.payload,
        SessionLogEventPayload::ItemFinished { item }
        if matches!(&item.body, switchboard_session_payloads::ItemBody::Assistant {
            body: switchboard_session_payloads::AssistantBody::Message { text }, ..
        } if text.text() == format!("answer-{SAVED}"))
    ));
    let witness = BeforeStop {
        path: setup.fixture.path.clone(),
        target: setup.target.clone(),
        operation: input.operation.to_string(),
        turn: input.turn.0.to_string(),
        prefix: after.iter().map(event_identity).collect(),
    };
    std::fs::write(
        root.join("before-stop.json"),
        serde_json::to_vec(&witness).unwrap(),
    )
    .unwrap();
    // The door has stopped. The parent owns TMPDIR and reopens both real files.
    std::process::exit(STOPPED_WITH_BACKLOG);
}

#[tokio::test]
async fn restart_after_a_second_stop_preserves_the_saved_prefix_and_submitted_write() {
    if let Some(root) = std::env::var_os(CHILD) {
        within_steps(
            2_000_000,
            "child checkpoint",
            stop_with_backlog(root.into()),
        )
        .await;
    }
    // The child runs its own scheduler guard. Counting the parent's yields
    // during its I/O would reintroduce a disk-speed limit.
    let root = tempfile::tempdir().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let selector = format!(
        "{module}::restart_after_a_second_stop_preserves_the_saved_prefix_and_submitted_write"
    );
    let stopped = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &selector, "--nocapture"])
        .env(CHILD, root.path())
        .env("TMPDIR", root.path())
        .kill_on_drop(true)
        .output()
        .await
        .unwrap();
    assert_eq!(
        stopped.status.code(),
        Some(STOPPED_WITH_BACKLOG),
        "child did not reach the hold: {}",
        String::from_utf8_lossy(&stopped.stderr)
    );
    within_steps(
        2_000_000,
        "restart from checkpoint",
        restart_from_checkpoint(root.path()),
    )
    .await;
}

async fn restart_from_checkpoint(root: &std::path::Path) {
    let before: BeforeStop =
        serde_json::from_slice(&std::fs::read(root.join("before-stop.json")).unwrap()).unwrap();
    assert!(
        before
            .path
            .canonicalize()
            .unwrap()
            .starts_with(root.canonicalize().unwrap())
    );
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    clock.advance(Duration::from_secs(12)).unwrap();
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&before.path).await.unwrap(),
    ));
    let path = before
        .path
        .with_file_name(switchboard_session_events::SESSION_LOG_FILE_NAME);
    let log = SessionLogWriter::open_running_for_test(&path, clock.clone())
        .await
        .unwrap();
    let restarted = recording_door(&store, &clock, &log, ScriptControls::default());
    let owner = restarted
        .door
        .open(before.target.clone(), Default::default())
        .unwrap();
    let restored = owner.restore_for_delivery(Uuid::now_v7()).await.unwrap();
    assert!(
        matches!(restored.reply, SessionOwnerReply::RestoreFinished(result)
        if matches!(result.disposition, RestoreDisposition::Restored { .. }))
    );
    let operation = OperationId::try_from(before.operation).unwrap();
    let row = store
        .lock()
        .await
        .inspect(&operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.stage, ProviderOperationStage::MayHaveDispatched);
    assert_eq!(row.effect, ProviderOperationEffect::Unknown);
    assert_eq!(
        row.reconciliation_state,
        ProviderReconciliationState::Unresolved
    );
    assert_eq!(row.terminal_stop_reason, None);
    let board = ProviderIdentity::session_to_board(&before.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    let (interrupted, prefix) = cut.events.split_last().unwrap();
    assert_eq!(
        prefix.iter().map(event_identity).collect::<Vec<_>>(),
        before.prefix
    );
    assert_eq!(prefix.len(), 1 + SAVED + 1);
    for (index, event) in cut.events.iter().enumerate() {
        assert_eq!(event.event_number, u64::try_from(index).unwrap() + 1);
    }
    assert!(
        matches!(&interrupted.record.payload, SessionLogEventPayload::TurnInterrupted { turn_id } if turn_id.as_str() == before.turn)
    );
    eprintln!(
        "restart: saved turn start and answer-0..4, lost only queued answer-5..99 (95 complete items), startup recorded one interruption, prompt unknown"
    );
    restarted.door.shutdown().await;
}

#[tokio::test]
async fn stopping_an_idle_session_needs_no_clock_step_or_unsaved_warning() {
    use tracing_subscriber::layer::SubscriberExt;
    within_steps(500_000, "idle stop without advancing the clock", async {
        let (sender, mut lines) = mpsc::unbounded_channel();
        let _subscriber = tracing::subscriber::set_default(
            tracing_subscriber::registry().with(RecordEvents(sender)),
        );
        let (setup, _log, _) = load_with_session_log(ScriptControls::default()).await;
        let _reader = attach_after_load(&setup).await;
        setup.door.shutdown().await;
        for (_, fields) in std::iter::from_fn(|| lines.try_recv().ok()) {
            assert!(
                !fields.contains("session stopped with unsaved records"),
                "{fields}"
            );
            assert!(
                !fields.contains("session stop waits for unsaved records"),
                "{fields}"
            );
            assert!(
                !fields.contains("session saved its waiting records"),
                "{fields}"
            );
        }
    })
    .await;
}
