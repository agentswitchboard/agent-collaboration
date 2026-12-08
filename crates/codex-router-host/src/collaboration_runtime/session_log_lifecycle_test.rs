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

/// Custody as the clean stop sees it, holding one close the log could not save. Its retry hands
/// that close to the real writer through the Host's log effects, as custody's own retry does
/// (custody's half is `wait_log_gate_test::a_kept_close_is_saved_by_one_retry_when_no_later_custody_step_comes`).
struct CustodyKeepingOneClose {
    effects: super::ApprovalLogEffects,
    writer: Arc<SessionLogWriter>,
    kept: std::sync::Mutex<Option<ApprovalWaitRecord>>,
}

impl CustodyKeepingOneClose {
    /// Keeps a close the log could not save, as custody does on `NotSaved`.
    fn keep(&self, record: ApprovalWaitRecord) {
        *self.kept.lock().expect("kept close") = Some(record);
    }
}

impl switchboard_approval_custody::ApprovalWaitForceCallbacks for CustodyKeepingOneClose {
    fn on_wait_forced(
        &self,
        _waiting_request: &switchboard_approval_ports::WaitingRequestId,
        _outcome: switchboard_approval_custody::WaitForceOutcome,
    ) {
    }

    fn on_wait_close_not_saved(&self, _close: switchboard_approval_custody::WaitLogClose) {}

    fn retry_unsaved_log_work(&self) {
        let kept = self.kept.lock().expect("kept close").take();
        if let Some(record) = kept {
            let writer = Arc::clone(&self.writer);
            self.effects.spawn(async move {
                writer
                    .record_wait_closed(record)
                    .await
                    .expect("the retried close saves");
            });
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_close_kept_after_a_failed_save_is_saved_by_a_clean_stop_with_no_later_custody_step() {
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
    let record = ApprovalWaitRecord {
        private_ref: private_ref.clone(),
        turn_id: None,
        item_id: None,
    };
    writer
        .force_wait_open(
            session_log_input(&session),
            record.clone(),
            fixed_v7(4).to_string(),
        )
        .await
        .expect("the wait's open is saved");
    // Its close failed to save earlier, so custody keeps it; nothing else happens before the
    // Host stops.
    let effects = lifecycle.approval_log_effects();
    let custody = Arc::new(CustodyKeepingOneClose {
        effects: effects.clone(),
        writer: Arc::clone(&writer),
        kept: std::sync::Mutex::new(Some(record)),
    });
    let callbacks: Arc<dyn switchboard_approval_custody::ApprovalWaitForceCallbacks> =
        custody.clone();
    effects.attach_custody(Arc::downgrade(&callbacks));
    let before_stop = stored_wait_state(&path, &private_ref).await;

    let stopped = lifecycle.drain_then_stop().await;
    let after_stop = stored_wait_state(&path, &private_ref).await;

    assert_eq!(before_stop.as_deref(), Some("open"));
    assert!(stopped.is_ok(), "the writer stopped cleanly");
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
    let record = ApprovalWaitRecord {
        private_ref: private_ref.clone(),
        turn_id: None,
        item_id: None,
    };
    writer
        .force_wait_open(
            session_log_input(&session),
            record.clone(),
            fixed_v7(4).to_string(),
        )
        .await
        .expect("the wait's open is saved");
    let effects = lifecycle.approval_log_effects();
    let custody = Arc::new(CustodyKeepingOneClose {
        effects: effects.clone(),
        writer: Arc::clone(&writer),
        kept: std::sync::Mutex::new(None),
    });
    let callbacks: Arc<dyn switchboard_approval_custody::ApprovalWaitForceCallbacks> =
        custody.clone();
    effects.attach_custody(Arc::downgrade(&callbacks));
    let stop_hold = lifecycle.keep_approval_custody();
    let custody_for_close = Arc::downgrade(&custody);
    drop(callbacks);
    drop(custody);

    let mut holder = sqlx::SqliteConnection::connect(&format!("sqlite://{}", path.display()))
        .await
        .expect("another connection");
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut holder)
        .await
        .expect("the other connection takes the write lock");
    let (start, started) = tokio::sync::oneshot::channel::<()>();
    let (report, first_save) = tokio::sync::oneshot::channel();
    let (unlock, unlocked) = tokio::sync::oneshot::channel::<()>();
    let close_writer = Arc::clone(&writer);
    let close_record = record.clone();
    effects.spawn(async move {
        started.await.expect("started");
        let first = close_writer.record_wait_closed(close_record.clone()).await;
        let not_saved = matches!(
            first,
            Err(switchboard_session_events::SessionLogCommitFailure::NotSaved(_))
        );
        if not_saved && let Some(custody) = custody_for_close.upgrade() {
            custody.keep(close_record);
        }
        let _sent = report.send(not_saved);
        unlocked.await.expect("unlocked");
    });
    let stopping = tokio::spawn(async move {
        let stopped = lifecycle.drain_then_stop().await;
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
    unlock.send(()).expect("the in-flight close ends");
    let stopped = stopping.await.expect("stop task");
    let after_stop = stored_wait_state(&path, &private_ref).await;

    assert!(
        first_save_failed,
        "the close's first save failed during the drain"
    );
    assert!(stopped.is_ok(), "the writer stopped cleanly");
    assert_eq!(
        after_stop.as_deref(),
        Some("closed"),
        "the kept close was retried after the drain and saved before the writer stopped"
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
