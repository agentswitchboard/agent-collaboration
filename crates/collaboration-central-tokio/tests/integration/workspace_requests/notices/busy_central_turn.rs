//! Native notice windows under contention for the central turn, held by
//! another batch (V12) or by a machine renewing its credential.
use super::super::engine_evidence::{
    assert_fixture_attempt_ids_are_uuid_v7, witness_fixture_attempt_ids,
};
use super::*;

use collaboration_central_core::engine_probe::{
    EngineRequestOutcome, InstanceKey, ProbeEvent, ProbeRequest, SeedProbe,
};
use fleet_contracts::{DecideMachineToken, MachineTokenDecision};
use runtime_primitives::SyncTime;

async fn read_rows(runtime: &Runtime, sql: &'static str) -> Vec<Vec<SqlValue>> {
    runtime
        .runtime()
        .statement_host()
        .read(Statement { sql, args: vec![] })
        .await
        .unwrap()
        .rows
}

async fn count(runtime: &Runtime, sql: &'static str) -> SqlValue {
    read_rows(runtime, sql).await[0][0].clone()
}
type Runtime = std::sync::Arc<
    collaboration_central_core::WorkspaceRuntime<
        collaboration_central_tokio::ObjectStorage,
        collaboration_central_tokio::TokioWorkspaceStores,
    >,
>;
const NOTICES: &str = "SELECT COUNT(*) FROM mail_messages WHERE message_kind='notice'";
const WINDOWS: &str = "SELECT COUNT(*) FROM mail_notification_windows";
const PENDING_WINDOWS: &str =
    "SELECT window_id, recipient_actor FROM mail_notification_windows ORDER BY recipient_actor";
const WINDOW_RECORDS: &str =
    "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='notice_window'";
fn integer(value: i64) -> SqlValue {
    SqlValue::Integer(value.try_into().unwrap())
}

async fn posted_windows() -> (Fixture, Runtime, m::Timestamp) {
    let f = Fixture::new().await;
    witness_fixture_attempt_ids(&f).await;
    let area = f.area(9700).await;
    let thread = f.thread(9701, area).await;
    joined_observer(&f, &thread).await;
    let reply = f.call(9702, post(&thread, vec![])).await;
    assert!(
        matches!(reply.result, m::WorkspaceResult::Done(_)),
        "{reply:?}"
    );
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let times = read_rows(&runtime, "SELECT due_at FROM mail_notification_windows").await;
    let SqlValue::Text(due) = &times[0][0] else {
        panic!("window due_at {times:?}");
    };
    let due = chrono::DateTime::parse_from_rfc3339(due)
        .unwrap()
        .with_timezone(&chrono::Utc);
    (f, runtime, due)
}

#[tokio::test]
async fn a_held_window_unit_never_delays_another_instances_engine_request() {
    let (mut f, runtime, due) = posted_windows().await;
    let windows = count(&runtime, WINDOWS).await;
    assert_ne!(windows, integer(0));
    let item = uuid::Uuid::parse_str("01890f2e-7b4c-7cc0-98c4-000000009703").unwrap();
    assert!(matches!(
        runtime
            .seed_probe(SeedProbe {
                key: item,
                group: uuid::Uuid::parse_str("01890f2e-7b4c-7cc0-98c4-000000009704").unwrap(),
                due: None,
                claim: "request".into(),
            })
            .await
            .unwrap(),
        central_storage::BatchOutcome::Applied { .. }
    ));

    // One token minted at the due instant covers every request below.
    f.set_utc(due).await;
    f.refresh_caller().await;

    // Due batch A starts at the window's due instant and is held inside its
    // window unit, before the commit, while it holds the central turn.
    // The native alarm driver would also find this work due; park it before its
    // drive guard so only this case's direct engine calls take the pauses.
    let _native_driver = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    let mut held = runtime
        .runtime()
        .pause_points()
        .hold_central(PausePoint::BeforeTimerCommit);
    f.set_utc(due).await;
    let batch = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.after_event().await }
    });
    held.until_held().await;

    // 31 s later a probe request on another instance claims a new due batch.
    f.set_utc(due + chrono::Duration::seconds(31)).await;
    let request = runtime.request_probe(
        &f.caller,
        ProbeRequest {
            request_id: id(9705),
            key: InstanceKey(item.to_string()),
            event: ProbeEvent::Run,
        },
    );
    let answer = tokio::select! {
        answer = request => answer.unwrap(),
        () = runtime.runtime().until_central_waiting(1) => {
            panic!("the request's due batch waited on the held window unit's central turn")
        }
    };
    assert!(
        matches!(answer, EngineRequestOutcome::Answer { .. }),
        "{answer:?}"
    );
    assert_eq!(
        count(&runtime, WINDOWS).await,
        windows,
        "the windows are still due"
    );
    assert_eq!(count(&runtime, NOTICES).await, integer(0));
    assert_eq!(
        count(&runtime, WINDOW_RECORDS).await,
        integer(0),
        "a skipped window unit is not a failure"
    );

    // Released, A delivers each window once, one window after another; a later
    // batch finds nothing.
    held.release();
    batch.await.unwrap().unwrap();
    assert_eq!(count(&runtime, NOTICES).await, windows);
    f.set_utc(due + chrono::Duration::seconds(65)).await;
    runtime.after_event().await.unwrap();
    assert_eq!(count(&runtime, NOTICES).await, windows, "no duplicate");
    assert_eq!(count(&runtime, WINDOWS).await, integer(0));
    assert_eq!(count(&runtime, WINDOW_RECORDS).await, integer(0));
    assert_fixture_attempt_ids_are_uuid_v7(
        &f,
        "a_held_window_unit_never_delays_another_instances_engine_request",
        &[],
    )
    .await;
    f.host.close().await;
}

async fn fresh_machine_token(f: &Fixture, runtime: &Runtime) -> String {
    let connection = f.caller.connection();
    let grant = runtime
        .decide_machine_token(&DecideMachineToken {
            organization_id: connection.organization_id().clone(),
            enrollment_id: connection.enrollment_id().clone(),
            client_id: connection.client_id().clone(),
        })
        .await
        .unwrap();
    let MachineTokenDecision::Grant {
        machine_id,
        enrollment_id,
        decided_at,
        grant_expires_at,
        ..
    } = grant
    else {
        panic!("renewal grant refused: {grant:?}");
    };
    signed::machine_token(
        connection.organization_id().as_str(),
        machine_id.as_str(),
        enrollment_id.as_str(),
        decided_at.0,
        grant_expires_at.0,
    )
    .unwrap()
}

async fn start_held_alarm(
    f: &Fixture,
    runtime: &Runtime,
    at: m::Timestamp,
) -> fleet_runtime::HeldPause {
    let engine = runtime.runtime();
    let mut pass = engine
        .pause_points()
        .hold_engine(PausePoint::BeforeDueContinuation, "1");
    let clock_move = f.clock.hold_move().await;
    assert_eq!(engine.statement_host().published_alarm().unwrap(), Some(at));
    let completed = engine.alarm_completion_count();
    let failures = engine.alarm_failures().len();
    clock_move
        .advance_to(SyncTime::from_unix_millis(at.timestamp_millis()))
        .unwrap();
    drop(clock_move);
    tokio::select! {
        () = pass.until_held() => pass,
        () = engine.until_alarm_completed(completed + 1) => panic!("alarm completed before the first pass"),
        () = engine.until_alarm_failed(failures + 1) => {
            panic!("alarm failed at {at}: {:?}", engine.alarm_failures())
        }
        () = engine.until_central_waiting(1) => {
            panic!("the alarm at {at} waited for the central turn")
        }
    }
}

#[tokio::test]
async fn a_window_due_during_renewal_fires_after_its_reply_without_a_clock_move() {
    let (mut f, runtime, due) = posted_windows().await;
    let engine = runtime.runtime();
    let pending = read_rows(&runtime, PENDING_WINDOWS).await;
    assert!(!pending.is_empty());

    // The initial grant lasts ten minutes. Both the current attachment and
    // its fresh replacement must still be valid when the pause ends.
    let before_due = due - chrono::Duration::minutes(2);
    f.advance_to(SyncTime::from_unix_millis(before_due.timestamp_millis()))
        .await;
    f.refresh_caller().await;
    f.advance(std::time::Duration::from_secs(60)).await;
    let attachment = f.caller.connection().attachment();
    let token = fresh_machine_token(&f, &runtime).await;
    let mut held = engine
        .pause_points()
        .hold_central(PausePoint::BeforeRenewalApplyingSample);
    let reply = std::sync::Arc::new(fleet_runtime::ReplyTurns::default());
    let mut renewal = tokio::spawn({
        let writer = reply.clone();
        let runtime = runtime.clone();
        async move { runtime.renew_for_writer(&attachment, &token, &writer).await }
    });
    tokio::select! {
        () = held.until_held() => {}
        early = &mut renewal => {
            early.unwrap().unwrap().unwrap();
            panic!("renewal finished before the applying sample was held")
        }
    }

    let invocations = engine.legacy_unit_invocations().windows;
    let started = engine.due_unit_starts().len();
    let completed = engine.alarm_completion_count();
    let before = engine.due_batch_starts().len();
    let first = start_held_alarm(&f, &runtime, due).await;
    let starts = engine.due_unit_starts();
    for window in &pending {
        assert!(
            starts[started..].iter().any(|unit| {
                unit.batch_start_unix_millis == due.timestamp_millis()
                    && unit.machine_kind == "notice_window"
                    && text(&unit.subject_key) == window[0]
            }),
            "window {window:?} did not start at {due}: {starts:?}"
        );
    }
    assert_eq!(
        engine.legacy_unit_invocations().windows,
        invocations,
        "window fired during renewal at {due}"
    );
    assert_eq!(
        count(&runtime, NOTICES).await,
        integer(0),
        "notice written during renewal"
    );
    assert_eq!(
        read_rows(&runtime, PENDING_WINDOWS).await,
        pending,
        "pending windows changed during renewal"
    );
    assert_eq!(
        count(&runtime, WINDOW_RECORDS).await,
        integer(0),
        "a busy turn charged a window attempt"
    );

    held.release();
    let renewed = renewal.await.unwrap().unwrap().unwrap();
    assert_eq!(renewed.central_time, due);
    first.release();
    assert_eq!(count(&runtime, NOTICES).await, integer(0));
    drop(reply);
    engine.until_alarm_completed(completed + 1).await;
    assert_eq!(
        &engine.due_batch_starts()[before..],
        &[due.timestamp_millis(); 2]
    );
    assert_eq!(f.clock.utc_now(), due);
    let notices = read_rows(
        &runtime,
        "SELECT recipient_actor FROM mail_messages WHERE message_kind='notice' ORDER BY recipient_actor",
    )
    .await;
    let expected: Vec<_> = pending.iter().map(|row| vec![row[1].clone()]).collect();
    assert_eq!(notices, expected, "one notice per window at {due}");
    assert_eq!(count(&runtime, WINDOWS).await, integer(0));
    assert_eq!(count(&runtime, WINDOW_RECORDS).await, integer(0));
    assert_fixture_attempt_ids_are_uuid_v7(
        &f,
        "a_window_due_during_renewal_fires_after_its_reply_without_a_clock_move",
        &[],
    )
    .await;
    f.host.close().await;
}
