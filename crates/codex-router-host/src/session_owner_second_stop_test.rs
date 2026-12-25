//! A second stop must wake every wait except a write already submitted to the disk.
use super::*;
use router_clock::{ClockInstant, ManualClock, RuntimeClock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    History,
    Busy,
    Retry,
    RetryWithHistory,
}

#[tokio::test(flavor = "current_thread")]
async fn second_stop_ends_while_history_is_still_held() {
    within_steps(
        2_000_000,
        "blocked history",
        second_stop_under(Block::History),
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn second_stop_ends_while_sqlite_is_still_busy() {
    within_steps(2_000_000, "busy log", second_stop_under(Block::Busy)).await;
}

#[tokio::test(flavor = "current_thread")]
async fn second_stop_wakes_the_retry_without_another_clock_step() {
    within_steps(2_000_000, "retry pause", second_stop_under(Block::Retry)).await;
}

#[tokio::test(flavor = "current_thread")]
async fn second_stop_during_retry_ends_even_when_history_blocks_rollback() {
    within_steps(
        2_000_000,
        "retry with held history",
        second_stop_under(Block::RetryWithHistory),
    )
    .await;
}

// A busy writer arms a separate 50 ms probe. The second deadline at 50 ms,
// or the later 100 ms deadline on its own, identifies the session's retry.
async fn wait_for_retry(
    log: &SessionLogWriter,
    key: &SessionLogKey,
    clock: &ManualClock,
    delay_ms: u64,
) {
    let due = clock.monotonic_now().after(Duration::from_millis(delay_ms));
    let expected = if delay_ms == 50 { 2 } else { 1 };
    within_steps(250_000, "writer and session retry armed", async {
        while clock
            .active_waits()
            .iter()
            .filter(|wait| wait.deadline == due && wait.first_polled_at.is_some())
            .count()
            < expected
        {
            // Serialize with an in-flight SQLite attempt before counting another step.
            let _head = log.head(key).await.unwrap();
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert_eq!(
        log.recording_health(key),
        RecordingHealth::Behind(RecordingBehindReason::Busy)
    );
}

async fn second_stop_under(block: Block) {
    let (sender, mut lines) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(RecordEvents(sender)));
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let fixture = StoreFixture::new(clock.clone()).await;
    let path = fixture
        .path
        .with_file_name(switchboard_session_events::SESSION_LOG_FILE_NAME);
    let (log, gate) = writer_gate::open_gated_writer(&fixture).await;
    let (turn, terminal) = RecordedTurn::start(fixture, &log, 3).await;
    let owner = turn.session.owner();
    let board = ProviderIdentity::session_to_board(&turn.session.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let mut history = None;
    let mut busy = None;
    if block == Block::History {
        history = Some(held_by_test(
            turn.session.hub.hold_history_for_test(board.clone()).await,
        ));
    } else {
        let mut holder =
            SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(path))
                .await
                .unwrap();
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut holder)
            .await
            .unwrap();
        busy = Some(held_by_test(holder));
    }
    turn.queue_answer(terminal).await;
    wait_for_writer_backlog(&log).await;
    if busy.is_some() {
        wait_for_retry(&log, &key, &clock, 50).await;
        if matches!(block, Block::Retry | Block::RetryWithHistory) {
            clock.advance(Duration::from_millis(50)).unwrap();
            wait_for_retry(&log, &key, &clock, 100).await;
        }
        if block == Block::RetryWithHistory {
            history = Some(held_by_test(
                turn.session.hub.hold_history_for_test(board).await,
            ));
        }
    }
    let expected = turn.items + 1;
    assert_eq!(owner.save_status_for_test().unsaved, expected);
    let door = &turn.session.door;
    door.finish_agent_work().await;
    let stop_now = CancellationToken::new();
    let mut stop = Box::pin(door.finish_saves(&stop_now));
    assert!(futures_util::poll!(&mut stop).is_pending());
    if block == Block::History {
        clock.advance(Duration::from_secs(10)).unwrap();
        assert!(futures_util::poll!(&mut stop).is_pending());
        let waiting = stop_lines(&mut lines);
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        assert!(waiting[0].1.contains(WAITING));
    }
    assert!(
        !log.is_idle() && count_scheduler_step(),
        "an intentional block must not disable the watchdog"
    );
    let requested = clock.monotonic_now();
    stop_now.cancel();
    within_steps(250_000, "second stop must finish before unlocking", stop).await;
    assert_eq!(clock.monotonic_now(), requested);
    assert!(door.shutdown_token_for_test().is_cancelled());

    // Both the session and the log must agree before releasing any fault.
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    assert_eq!(cut.events.len(), 1);
    assert_saved_items(&cut, &turn.input, 0);
    let missing = turn.items + 2 - cut.events.len();
    let status = owner.save_status_for_test();
    assert_eq!((status.unsaved, status.lost), (0, missing));
    let report = stop_lines(&mut lines);
    assert_eq!(report.len(), 1, "{report:?}");
    let (level, fields) = &report[0];
    assert_eq!(*level, tracing::Level::WARN);
    let age = requested
        .saturating_duration_since(ClockInstant::ZERO)
        .as_millis();
    assert!(
        fields.contains(LOST)
            && fields.contains(&format!("session_id={SCRIPTED_SESSION:?} "))
            && fields.contains(&format!("waiting_publications={missing} "))
            && fields.contains("refused_publications=0 ")
            && fields.contains(&format!("oldest_unsaved_ms={age} ")),
        "{fields}"
    );

    drop(history);
    if let Some((mut holder, _watchdog)) = busy {
        sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();
    }
    gate.finish().await;
    assert_eq!(
        log.durable_cut(&key, 0).await.unwrap().unwrap().events,
        cut.events
    );
}

#[tokio::test(flavor = "current_thread")]
async fn stop_saves_the_whole_turn_when_history_is_released_without_a_second_request() {
    within_steps(2_000_000, "released history", async {
        let (sender, mut lines) = mpsc::unbounded_channel();
        let _subscriber = tracing::subscriber::set_default(
            tracing_subscriber::registry().with(RecordEvents(sender)),
        );
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let fixture = StoreFixture::new(clock.clone()).await;
        let (log, gate) = writer_gate::open_gated_writer(&fixture).await;
        let (turn, terminal) = RecordedTurn::start(fixture, &log, 3).await;
        let board = ProviderIdentity::session_to_board(&turn.session.target).unwrap();
        let history = held_by_test(turn.session.hub.hold_history_for_test(board).await);
        turn.queue_answer(terminal).await;
        turn.session.door.finish_agent_work().await;
        let stop_now = CancellationToken::new();
        let mut wait = Box::pin(turn.session.door.finish_saves(&stop_now));
        assert!(futures_util::poll!(&mut wait).is_pending());
        clock.advance(Duration::from_secs(10)).unwrap();
        assert!(futures_util::poll!(&mut wait).is_pending());
        let waiting = stop_lines(&mut lines);
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        assert!(waiting[0].1.contains(WAITING));
        drop(history);
        wait.await;
        gate.finish().await;
        turn.assert_saved(&log).await;
        let report = stop_lines(&mut lines);
        assert_eq!(report.len(), 1, "{report:?}");
        assert_eq!(report[0].0, tracing::Level::INFO);
        assert!(report[0].1.contains(SAVED));
    })
    .await;
}
