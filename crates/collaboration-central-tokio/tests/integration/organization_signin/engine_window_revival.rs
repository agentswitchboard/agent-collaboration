//! V2 for one notice window on the native host, through the real admin route:
//! the window fails under its own `notice_window` record, recovers by itself,
//! restarts its 60-day period, retires at 60 days, stays stopped, and comes back
//! only by EngineRetry.
// Test-only module: clippy's test allowances (clippy.toml) apply to its helpers.
#![cfg(test)]
use super::engine_admin_support::*;
use super::engine_unit_revival::{automation_messages, days, failing};
use super::support::text;
use crate::workspace_requests::engine_evidence::{
    assert_every_written_attempt_id_is_uuid_v7, install_attempt_id_witness,
};
use central_storage::SqlValue;
use serde_json::json;
use workspace_model as m;

const WINDOW: &str = "notice_window";

async fn notices(engine: &EngineOrg, recipient: &m::ActorIdentityId) -> i64 {
    engine
        .count(
            "SELECT COUNT(*) FROM mail_messages WHERE message_kind='notice' AND recipient_actor=?",
            vec![text(recipient)],
        )
        .await
}
/// The recipient's open window and its due time.
async fn open_window(engine: &EngineOrg, recipient: &m::ActorIdentityId) -> (String, Time) {
    let rows = engine
        .rows(
            "SELECT window_id,due_at FROM mail_notification_windows WHERE recipient_actor=?",
            vec![text(recipient)],
        )
        .await;
    let [SqlValue::Text(window), SqlValue::Text(due)] = rows[0].as_slice() else {
        panic!("window shape: {rows:?}")
    };
    (window.clone(), due.parse().unwrap())
}
/// Corrupts one window by removing its items; returns them for the repair.
async fn break_window(engine: &EngineOrg, window: &str) -> Vec<Vec<SqlValue>> {
    let items = engine
        .rows(
            "SELECT window_item_id,window_id,workspace_id,thread_id,change_id,created_at,updated_at FROM mail_notification_window_items WHERE window_id=?",
            vec![text(window)],
        )
        .await;
    assert!(!items.is_empty());
    engine
        .raw(
            "DELETE FROM mail_notification_window_items WHERE window_id=?",
            vec![text(window)],
        )
        .await;
    items
}
async fn repair_window(engine: &EngineOrg, items: Vec<Vec<SqlValue>>) {
    for row in items {
        engine.raw("INSERT INTO mail_notification_window_items(window_item_id,window_id,workspace_id,thread_id,change_id,created_at,updated_at) VALUES (?,?,?,?,?,?,?)", row).await;
    }
}

async fn assert_window_retry_projection(engine: &EngineOrg, window: &str, retry: Time) {
    let projection = engine.rows(
        "SELECT effective_due_ms FROM engine_due_entries WHERE work_kind='notice_window' AND entry_role='item' AND subject_key=?",
        vec![text(window)],
    ).await;
    assert_eq!(
        projection,
        [[integer(retry.timestamp_millis())]],
        "the window's own due entry must carry its retry mark"
    );
}

/// Windows of other recipients, which fire on their own in the first batch.
async fn other_windows(engine: &EngineOrg, recipient: &m::ActorIdentityId) -> u64 {
    u64::try_from(
        engine
            .count(
                "SELECT COUNT(*) FROM mail_notification_windows WHERE recipient_actor<>?",
                vec![text(recipient)],
            )
            .await,
    )
    .unwrap()
}

#[tokio::test]
async fn a_notice_window_recovers_restarts_its_period_retires_at_60_days_and_returns_by_retry() {
    let engine = EngineOrg::new().await;
    install_attempt_id_witness(engine.runtime().await.runtime().statement_host()).await;
    let thread = engine.thread().await;
    let recipient = engine.observer(&thread).await;
    engine.post(&thread).await;
    let (window, due) = open_window(&engine, &recipient).await;
    let wake = engine.wake(due, "healthy wake").await;
    let automation = engine.automation(due, "healthy automation").await;
    let items = break_window(&engine, &window).await;
    let others = other_windows(&engine, &recipient).await;
    let base = engine.invocations().await.windows;

    engine.set(due).await;
    engine.after_event().await;

    assert_eq!(engine.wake_messages(&wake).await, 1);
    assert_eq!(automation_messages(&engine, &automation).await, 1);
    assert_eq!(
        engine.record(WINDOW, &window).await,
        failing(1, due + minutes(5))
    );
    assert_window_retry_projection(&engine, &window, due + minutes(5)).await;
    assert_eq!(notices(&engine, &recipient).await, 0, "no window delivered");
    for count in 2..=3 {
        engine.set(due + minutes(5 * (count - 1))).await;
        engine.after_event().await;
        assert_eq!(
            engine.record(WINDOW, &window).await,
            failing(count, due + minutes(5 * count))
        );
    }
    assert_eq!(
        engine.invocations().await.windows,
        base + 3 + others,
        "the broken window ran three times; every other window once"
    );

    // Automatic recovery before retirement.
    repair_window(&engine, items).await;
    engine.set(due + minutes(15)).await;
    engine.after_event().await;
    assert!(
        engine.record(WINDOW, &window).await.is_empty(),
        "record deleted"
    );
    assert_eq!(
        notices(&engine, &recipient).await,
        1,
        "the Notice goes out once"
    );

    // Broken again: a new record at count 1 restarts the 60-day period.
    engine.post(&thread).await;
    let (window, first_failure) = open_window(&engine, &recipient).await;
    let items = break_window(&engine, &window).await;
    engine.set(first_failure).await;
    engine.after_event().await;
    assert_eq!(
        engine.record(WINDOW, &window).await,
        failing(1, first_failure + minutes(5))
    );
    let before_sixty = first_failure + days(60) - minutes(5);
    engine.set(before_sixty).await;
    engine.after_event().await;
    assert_eq!(
        engine.record(WINDOW, &window).await,
        failing(2, first_failure + days(60)),
        "one mark before 60 days: still failing"
    );
    engine.set(first_failure + days(60)).await;
    engine.after_event().await;
    let retired = engine.record(WINDOW, &window).await;
    assert_eq!(
        retired[0][..3],
        [text("retired"), integer(3), SqlValue::Null],
        "at 60 days: retired"
    );
    let attempt = engine.attempt_id(WINDOW, &window).await;
    let health = engine.health().await;
    assert_eq!(kind_health(&health, WINDOW)["retired"], 1);
    let page = engine.retired(None, 100).await;
    assert!(
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == WINDOW && item["subjectKey"] == window.as_str()),
        "the retired window is listed by its own id: {page}"
    );

    // Retired stays retired, even repaired.
    repair_window(&engine, items).await;
    let stopped = engine.invocations().await.windows;
    let mut last = first_failure + days(60);
    for step in 1..=4 {
        last = first_failure + days(60) + minutes(5 * step);
        engine.set(last).await;
        engine.after_event().await;
    }
    assert_eq!(
        engine.invocations().await.windows,
        stopped,
        "invoked zero times"
    );
    assert_eq!(notices(&engine, &recipient).await, 1, "no Notice");

    // Admin revival.
    assert_eq!(
        engine.retry(&attempt).await,
        json!({"result":"engineRetried"})
    );
    assert!(engine.record(WINDOW, &window).await.is_empty());
    let alarm = engine.alarm_ms().await.expect("the alarm is published");
    assert_eq!(
        alarm,
        (last + chrono::Duration::seconds(30)).timestamp_millis(),
        "P4 floor after the last batch"
    );
    assert_eq!(engine.invocations().await.windows, stopped);
    engine
        .set(chrono::DateTime::from_timestamp_millis(alarm).unwrap())
        .await;
    engine.after_event().await;
    assert_eq!(engine.invocations().await.windows, stopped + 1, "runs once");
    assert_eq!(
        notices(&engine, &recipient).await,
        2,
        "the Notice goes out once"
    );
    assert!(
        engine.record(WINDOW, &window).await.is_empty(),
        "no record remains"
    );
    assert_every_written_attempt_id_is_uuid_v7(
        engine.runtime().await.runtime().statement_host(),
        "a_notice_window_recovers_restarts_its_period_retires_at_60_days_and_returns_by_retry",
        &[],
    )
    .await;
    engine.close().await;
}
