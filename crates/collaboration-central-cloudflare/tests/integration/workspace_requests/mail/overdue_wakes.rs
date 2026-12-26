use super::super::{
    Statement,
    support::{Fixture, text},
};
use super::engine_event_support::{at, callbacks, count, ms, set_wake, stamp, wake_state};
use super::engine_probe_support::{
    Runtime, alarm_ms, integer, now, probe_id, raw, runtime, set_now,
};
use central_storage::SqlValue;
use fleet_runtime::EngineReadFault;

async fn first_answer(runtime: &Runtime) {
    let event = collaboration_central_core::EngineAdminControl::Health {};
    let _: serde_json::Value = runtime
        .control("engine-admin-control", &event)
        .await
        .unwrap();
}

async fn wake_effects(runtime: &Runtime) -> Vec<Vec<SqlValue>> {
    runtime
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
async fn admitted_wake_committed_after_due_fires_after_the_reply() {
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let start = now(&fixture);
    let preceding_batch = at(start, 4, 45, 0);
    let due = at(start, 5, 0, 0);
    let committed = at(start, 5, 1, 0);
    let request_alarm = at(start, 10, 0, 0);
    let next_mark = at(start, 10, 0, 0);
    let before_batch = central.legacy_unit_invocations().await;
    super::super::engine_v2_support::seed_workspace_drain(
        &central,
        &fixture.workspace,
        preceding_batch,
    )
    .await;
    set_now(&fixture, preceding_batch);
    let future = set_wake(&fixture, 45351, next_mark).await;
    assert!(
        central
            .control::<bool>("until-reply-drains-settle", &())
            .await
            .unwrap()
    );
    let after_batch = central.legacy_unit_invocations().await;
    assert_eq!(
        after_batch.windows, before_batch.windows,
        "no notice window is open"
    );
    assert_eq!(after_batch.drains, before_batch.drains + 1);
    assert_eq!(alarm_ms(&central).await, ms(next_mark));
    let callbacks_before = callbacks(&central).await;

    let point = "beforeWakeRequestCommit";
    let transition = "beforeTimerCommit";
    set_now(&fixture, at(start, 4, 59, 0));
    assert!(
        central
            .control::<bool>("hold-central", &point)
            .await
            .unwrap()
    );
    assert!(
        central
            .control::<bool>("hold-central", &transition)
            .await
            .unwrap()
    );
    let mut request = std::pin::pin!(set_wake(&fixture, 45352, due));
    tokio::select! {
        wake = &mut request => panic!("wake {wake} answered before its held commit"),
        held = central.control::<bool>("until-held-central", &point) => assert!(held.unwrap()),
    }
    assert!(wake_effects(&central).await.is_empty());
    assert_eq!(alarm_ms(&central).await, ms(next_mark));
    set_now(&fixture, committed);
    assert!(
        central
            .control::<bool>("clock", &committed.timestamp_millis())
            .await
            .unwrap()
    );
    assert!(
        central
            .control::<bool>("release-central", &point)
            .await
            .unwrap()
    );
    let wake = request.await;
    assert!(
        central
            .control::<bool>("until-held-central", &transition)
            .await
            .unwrap()
    );
    assert!(wake_effects(&central).await.is_empty());
    assert_eq!(alarm_ms(&central).await, ms(request_alarm));
    assert!(
        central
            .control::<bool>("release-central", &transition)
            .await
            .unwrap()
    );
    assert!(
        central
            .control::<bool>("until-reply-drains-settle", &())
            .await
            .unwrap()
    );

    assert_eq!(wake_state(&central, &wake).await, text("done"));
    assert_eq!(
        wake_effects(&central).await,
        vec![vec![text(&wake), stamp(committed)]]
    );
    assert_eq!(wake_state(&central, &future).await, text("active"));
    assert_eq!(alarm_ms(&central).await, ms(next_mark));
    assert_eq!(callbacks(&central).await, callbacks_before);
    let after_commit = central.legacy_unit_invocations().await;
    assert_eq!(after_commit.windows, after_batch.windows);
    assert_eq!(after_commit.drains, after_batch.drains);
    fixture.host.close().await;
}

async fn wake_attempts(runtime: &Runtime) -> Vec<Vec<SqlValue>> {
    runtime.read(Statement {
        sql: "SELECT machine_kind, subject_key, state, failure_count, next_try_at
              FROM engine_work_attempts
              WHERE machine_kind='wake_timer' OR (machine_kind='engine_source' AND subject_key='wake_timer')",
        args: vec![],
    }).await.unwrap().rows
}

async fn assert_cold_state(runtime: &Runtime, wake: &workspace_ids::WakeId, due: SqlValue) {
    let rows = runtime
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
    let start = now(&fixture);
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

    assert!(opened.control::<bool>("raw-drop-alarm", &()).await.unwrap());
    drop(opened);
    fixture.reopen().await;
    set_now(&fixture, first_open);
    let reopened = runtime(&fixture).await;

    assert_eq!(wake_state(&reopened, &healthy).await, text("active"));
    assert!(wake_effects(&reopened).await.is_empty());
    first_answer(&reopened).await;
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
    assert_eq!(alarm_ms(&reopened).await, ms(retry));

    assert!(
        reopened
            .control::<bool>("raw-drop-alarm", &())
            .await
            .unwrap()
    );
    drop(reopened);
    fixture.reopen().await;
    set_now(&fixture, at(start, 9 * 60 + 36, 0, 0));
    let retired = runtime(&fixture).await;
    assert_eq!(wake_effects(&retired).await, expected_mail);
    first_answer(&retired).await;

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
    assert_eq!(alarm_ms(&retired).await, ms(next_mark));
    fixture.host.close().await;
}

#[tokio::test]
async fn cold_open_isolates_wake_source_read_fault_without_bricking_runtime_boot() {
    let mut fixture = Fixture::new().await;
    let opened = runtime(&fixture).await;
    let start = now(&fixture);
    let wake = set_wake(&fixture, 45358, at(start, 5 * 60, 0, 0)).await;

    assert!(opened.control::<bool>("raw-drop-alarm", &()).await.unwrap());
    drop(opened);
    fixture.reopen().await;
    set_now(&fixture, at(start, 9 * 60 + 31, 0, 0));
    let reopened = runtime(&fixture).await;
    reopened
        .inject_engine_read_fault(EngineReadFault {
            kind: "wake_timer".into(),
        })
        .await;

    assert!(wake_attempts(&reopened).await.is_empty());
    first_answer(&reopened).await;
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
    let start = now(&fixture);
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

    assert!(opened.control::<bool>("raw-drop-alarm", &()).await.unwrap());
    drop(opened);
    fixture.reopen().await;
    set_now(&fixture, at(start, 9 * 60 + 31, 0, 0));
    let reopened = runtime(&fixture).await;
    first_answer(&reopened).await;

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
async fn cold_open_confirms_cover_then_the_first_answer_releases_due_wakes() {
    let mut fixture = Fixture::new().await;
    let opened = runtime(&fixture).await;
    let start = now(&fixture);
    let due = at(start, 5, 0, 0);
    let reopened_at = at(start, 9, 31, 0);
    let next_mark = at(start, 10, 0, 0);
    let wake = set_wake(&fixture, 45353, due).await;
    let future = set_wake(&fixture, 45354, next_mark).await;
    assert_eq!(wake_state(&opened, &wake).await, text("active"));
    assert!(wake_effects(&opened).await.is_empty());
    assert_eq!(alarm_ms(&opened).await, ms(due));
    let callbacks_before = callbacks(&opened).await;
    assert!(opened.control::<bool>("raw-drop-alarm", &()).await.unwrap());
    assert_eq!(alarm_ms(&opened).await, None);
    drop(opened);

    fixture.reopen().await;
    set_now(&fixture, reopened_at);
    let reopened = runtime(&fixture).await;

    assert_eq!(wake_state(&reopened, &wake).await, text("active"));
    assert_eq!(wake_state(&reopened, &future).await, text("active"));
    assert!(wake_effects(&reopened).await.is_empty());
    assert_eq!(alarm_ms(&reopened).await, ms(next_mark));
    assert!(reopened.due_unit_starts().await.is_empty());
    first_answer(&reopened).await;
    assert_eq!(wake_state(&reopened, &wake).await, text("done"));
    // The next wake is inside the ordinary pass's 50-second horizon.
    assert_eq!(wake_state(&reopened, &future).await, text("done"));
    let effects = wake_effects(&reopened).await;
    assert_eq!(effects.len(), 2);
    assert!(effects.contains(&vec![text(&wake), stamp(reopened_at)]));
    assert!(effects.contains(&vec![text(&future), stamp(reopened_at)]));
    // Alarms stand on five-minute marks.
    assert_eq!(
        alarm_ms(&reopened).await,
        ms(next_mark + chrono::Duration::hours(24))
    );
    assert_eq!(callbacks(&reopened).await, callbacks_before);
    fixture.host.close().await;
}
