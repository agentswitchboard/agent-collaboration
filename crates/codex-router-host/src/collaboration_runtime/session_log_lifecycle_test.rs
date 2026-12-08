use std::sync::Arc;

use sqlx::Connection as _;
use switchboard_session_events::{
    ApprovalWaitRecord, RecordingBudget, SessionLogWriter, session_log_input,
};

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
    let mut lifecycle = SessionLogLifecycle::start(writer_task);
    let session: message_board::SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": fixed_v7(1), "endpointId": "claude-local"},
        "sessionId": fixed_v7(2),
    }))
    .expect("session");
    let private_ref = fixed_v7(3).to_string();
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let (answer, answered) = tokio::sync::oneshot::channel();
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

    let stopping = tokio::spawn(async move { lifecycle.drain_then_stop().await });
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
