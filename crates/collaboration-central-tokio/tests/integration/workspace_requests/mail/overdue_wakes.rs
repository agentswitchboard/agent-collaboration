use super::super::{
    Statement,
    support::{Fixture, text},
};
use super::engine_event_support::{at, count, driver_settled, ms, set_wake, stamp, wake_state};
use super::engine_probe_support::{Runtime, alarm_ms, integer, probe_id, raw, runtime};
use central_storage::SqlValue;
use fleet_runtime::{EngineReadFault, PausePoint};
use router_clock::RuntimeClock;

async fn wake_effects(runtime: &Runtime) -> Vec<Vec<SqlValue>> {
    runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT json_extract(body, '$.wakeId'), created_at
                  FROM mail_messages WHERE message_kind='wake'",
            args: vec![],
        })
        .await
        .unwrap()
        .rows
}

#[tokio::test]
async fn admitted_wake_committed_after_due_fires_inside_request_spacing() {
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let preceding_batch = at(start, 4, 45, 0);
    let due = at(start, 5, 0, 0);
    let committed = at(start, 5, 1, 0);
    let request_alarm_floor = at(start, 5, 15, 0);
    let next_mark = at(start, 10, 0, 0);
    fixture.set_utc(preceding_batch).await;
    let future = set_wake(&fixture, 45351, next_mark).await;
    assert_eq!(
        central
            .runtime()
            .due_batch_snapshot()
            .last_start_unix_millis,
        ms(preceding_batch)
    );
    assert_eq!(alarm_ms(&central), ms(next_mark));
    driver_settled(&fixture, &central).await;
    let callbacks = central.runtime().alarm_completion_count();

    fixture.set_utc(at(start, 4, 59, 0)).await;
    let mut held = central
        .runtime()
        .pause_points()
        .hold_central(PausePoint::BeforeWakeRequestCommit);
    let mut held_transition = central
        .runtime()
        .pause_points()
        .hold_central(PausePoint::BeforeTimerCommit);
    let mut request = std::pin::pin!(set_wake(&fixture, 45352, due));
    tokio::select! {
        wake = &mut request => panic!("wake {wake} answered before its held commit"),
        () = held.until_held() => {}
    }
    assert!(wake_effects(&central).await.is_empty());
    assert_eq!(alarm_ms(&central), ms(next_mark));
    fixture.set_utc(committed).await;
    held.release();
    tokio::select! {
        wake = &mut request => panic!("wake {wake} answered before its guarded transition"),
        () = held_transition.until_held() => {}
    }
    assert!(wake_effects(&central).await.is_empty());
    assert_eq!(alarm_ms(&central), ms(request_alarm_floor));
    held_transition.release();
    let wake = request.await;

    assert_eq!(wake_state(&central, &wake).await, text("done"));
    assert_eq!(
        wake_effects(&central).await,
        vec![vec![text(&wake), stamp(committed)]]
    );
    assert_eq!(wake_state(&central, &future).await, text("active"));
    assert_eq!(alarm_ms(&central), ms(next_mark));
    assert_eq!(central.runtime().alarm_completion_count(), callbacks);
    assert_eq!(
        central
            .runtime()
            .due_batch_snapshot()
            .last_start_unix_millis,
        ms(preceding_batch),
        "the ordinary due batch was still inside its request spacing"
    );
    fixture.host.close().await;
}

async fn wake_attempts(runtime: &Runtime) -> Vec<Vec<SqlValue>> {
    runtime.runtime().statement_host().read(Statement {
        sql: "SELECT machine_kind, subject_key, state, failure_count, next_try_at
              FROM engine_work_attempts
              WHERE machine_kind='wake_timer' OR (machine_kind='engine_source' AND subject_key='wake_timer')",
        args: vec![],
    }).await.unwrap().rows
}

async fn assert_cold_state(runtime: &Runtime, wake: &workspace_ids::WakeId, due: SqlValue) {
    let rows = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT effective_due_ms FROM engine_due_entries
              WHERE work_kind='wake_timer' AND entry_role='item' AND subject_key=?",
            args: vec![text(wake)],
        })
        .await
        .unwrap()
        .rows;
    assert_eq!(rows, vec![vec![due]]);
    assert_eq!(wake_state(runtime, wake).await, text("active"));
    assert_organization_readable(runtime).await;
}

async fn assert_organization_readable(runtime: &Runtime) {
    assert_eq!(
        count(
            runtime,
            "SELECT COUNT(*) FROM login_machines WHERE state='enrolled'",
            vec![]
        )
        .await,
        1
    );
}

#[tokio::test]
async fn cold_open_isolates_unreadable_wake_entry_and_fires_healthy_overdue_wake() {
    let mut fixture = Fixture::new().await;
    let opened = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let due = at(start, 5 * 60, 0, 0);
    let first_open = at(start, 9 * 60 + 31, 0, 0);
    let retry = at(start, 9 * 60 + 35, 0, 0);
    let next_mark = at(start, 10 * 60, 0, 0);
    let corrupt = set_wake(&fixture, 45355, due).await;
    let healthy = set_wake(&fixture, 45356, due).await;
    let future = set_wake(&fixture, 45357, next_mark).await;
    raw(
        &opened,
        "UPDATE engine_due_entries SET occurrence_ms=9223372036855
                  WHERE work_kind='wake_timer' AND entry_role='item' AND subject_key=?",
        vec![text(&corrupt)],
    )
    .await;

    driver_settled(&fixture, &opened).await;
    fixture.set_utc(first_open).await;
    drop(opened);
    fixture.reopen().await;
    let reopened = runtime(&fixture).await;

    assert_eq!(wake_state(&reopened, &healthy).await, text("done"));
    let expected_mail = vec![vec![text(&healthy), stamp(first_open)]];
    assert_eq!(wake_effects(&reopened).await, expected_mail);
    assert_eq!(
        wake_attempts(&reopened).await,
        vec![vec![
            text("wake_timer"),
            text(&corrupt),
            text("failing"),
            integer(1),
            stamp(retry)
        ]]
    );
    assert_cold_state(&reopened, &corrupt, integer(retry.timestamp_millis())).await;
    assert_eq!(alarm_ms(&reopened), ms(retry));

    driver_settled(&fixture, &reopened).await;
    fixture.set_utc(at(start, 9 * 60 + 36, 0, 0)).await;
    drop(reopened);
    fixture.reopen().await;
    let retired = runtime(&fixture).await;

    assert_eq!(
        wake_attempts(&retired).await,
        vec![vec![
            text("wake_timer"),
            text(&corrupt),
            text("retired"),
            integer(2),
            SqlValue::Null
        ]]
    );
    assert_cold_state(&retired, &corrupt, SqlValue::Null).await;
    assert_eq!(wake_effects(&retired).await, expected_mail);
    assert_eq!(wake_state(&retired, &future).await, text("active"));
    assert_eq!(alarm_ms(&retired), ms(next_mark));
    fixture.host.close().await;
}

#[tokio::test]
async fn cold_open_isolates_wake_source_read_fault_without_bricking_runtime_boot() {
    let mut fixture = Fixture::new().await;
    let opened = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let wake = set_wake(&fixture, 45358, at(start, 5 * 60, 0, 0)).await;

    driver_settled(&fixture, &opened).await;
    fixture.set_utc(at(start, 9 * 60 + 31, 0, 0)).await;
    drop(opened);
    fixture
        .reopen_with_pre_open_read_fault(EngineReadFault {
            kind: "wake_timer".into(),
        })
        .await;
    let reopened = runtime(&fixture).await;

    assert_eq!(
        wake_attempts(&reopened).await,
        vec![vec![
            text("engine_source"),
            text("wake_timer"),
            text("failing"),
            integer(1),
            stamp(at(start, 9 * 60 + 35, 0, 0))
        ]]
    );
    assert_eq!(wake_state(&reopened, &wake).await, text("active"));
    assert!(wake_effects(&reopened).await.is_empty());
    assert_organization_readable(&reopened).await;
    fixture.host.close().await;
}

#[tokio::test]
async fn cold_open_skips_wake_recovery_when_wake_source_is_retired() {
    let mut fixture = Fixture::new().await;
    let opened = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let wake = set_wake(&fixture, 45359, at(start, 5 * 60, 0, 0)).await;
    raw(&opened,
        "INSERT INTO engine_work_attempts (attempt_id, machine_kind, subject_key, state,
            failure_count, next_try_at, last_failure, last_failure_detail, first_failed_at,
            last_failed_at, retired_at, created_at, updated_at)
         VALUES (?1,'engine_source','wake_timer','retired',2,NULL,'corrupt_row','injected',?2,?2,?2,?2,?2)",
        vec![text(probe_id(45360)), stamp(start)]).await;
    raw(&opened,
        "INSERT INTO engine_due_entries (due_entry_id, work_kind, entry_role, subject_key,
            effective_due_ms, created_at, updated_at)
         VALUES (?1,'wake_timer','source_control','wake_timer',NULL,?2,?2)
         ON CONFLICT(work_kind,entry_role,subject_key) DO UPDATE SET effective_due_ms=NULL, updated_at=excluded.updated_at",
        vec![text(probe_id(45361)), stamp(start)]).await;

    driver_settled(&fixture, &opened).await;
    fixture.set_utc(at(start, 9 * 60 + 31, 0, 0)).await;
    drop(opened);
    fixture.reopen().await;
    let reopened = runtime(&fixture).await;

    assert_eq!(wake_state(&reopened, &wake).await, text("active"));
    assert!(wake_effects(&reopened).await.is_empty());
    assert_eq!(
        wake_attempts(&reopened).await,
        vec![vec![
            text("engine_source"),
            text("wake_timer"),
            text("retired"),
            integer(2),
            SqlValue::Null
        ]]
    );
    assert_organization_readable(&reopened).await;
    fixture.host.close().await;
}

#[tokio::test]
async fn cold_open_fires_an_overdue_accepted_wake_before_the_next_mark() {
    let mut fixture = Fixture::new().await;
    let opened = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let due = at(start, 5, 0, 0);
    let reopened_at = at(start, 9, 31, 0);
    let next_mark = at(start, 10, 0, 0);
    let wake = set_wake(&fixture, 45353, due).await;
    let future = set_wake(&fixture, 45354, next_mark).await;
    assert_eq!(alarm_ms(&opened), ms(due));
    driver_settled(&fixture, &opened).await;

    // Move UTC without advancing the scheduled driver's monotonic deadline.
    fixture.set_utc(reopened_at).await;
    assert_eq!(wake_state(&opened, &wake).await, text("active"));
    assert!(wake_effects(&opened).await.is_empty());
    drop(opened);
    fixture.reopen().await;
    let reopened = runtime(&fixture).await;

    assert_eq!(wake_state(&reopened, &wake).await, text("done"));
    assert_eq!(
        wake_effects(&reopened).await,
        vec![vec![text(&wake), stamp(reopened_at)]]
    );
    assert_eq!(wake_state(&reopened, &future).await, text("active"));
    // The next wake is inside a regular batch's look-ahead. A cold claim
    // would also floor its alarm at 10:10:01, one second after its due time.
    assert_eq!(alarm_ms(&reopened), ms(next_mark));
    assert!(reopened.runtime().due_batch_starts().is_empty());
    assert_eq!(reopened.runtime().alarm_completion_count(), 0);
    fixture.host.close().await;
}
