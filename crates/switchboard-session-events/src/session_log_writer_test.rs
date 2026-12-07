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

#[tokio::test]
async fn work_older_than_the_budget_marks_its_session_behind_until_a_timely_save() {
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
    // The writer is not running yet: the queued save ages past the 500 ms budget.
    clock.advance(Duration::from_millis(800)).expect("advance");
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    late_receipt.await.expect("answered").expect("saved");

    let behind = writer.recording_health(&late.session_key);
    let untouched = writer.recording_health(&other.session_key);
    writer
        .commit_events(
            late.session_key.clone(),
            None,
            vec![turn_started(&writer, "turn-2")],
        )
        .await
        .expect("timely save");
    let caught_up = writer.recording_health(&late.session_key);

    assert_eq!(
        behind,
        RecordingHealth::Behind(RecordingBehindReason::Overdue)
    );
    assert_eq!(untouched, RecordingHealth::Current);
    assert_eq!(caught_up, RecordingHealth::Current);
    stop.cancel();
    running.await.expect("writer stopped");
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
