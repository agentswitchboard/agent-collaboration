//! S4a wakes through Central's real alarm path inside the Workerd bundle while the target's
//! Router holds no socket: a hand-off is retried once at the next mark and then retired, with
//! no offer ever queued, and a damaged wake or delivery is charged to its own attempt record
//! while its healthy neighbour goes on. The connected journeys run over the real socket in
//! `machine_link::s4a_wake_links`.
use super::super::{Statement, support::*};
use super::engine_probe_support::{Runtime, now, runtime, set_now};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, StatementBatch,
    StoreFailure,
};
use serde_json::{Value, json};
use workspace_ids::{MessageId, SessionRef, WakeId};
use workspace_model::Timestamp;
use workspace_model::s4a_wake_wire::{
    WakeActor, WakeAnswer, WakeCommand, WakeCommandReply, WakeResult,
};

const FIVE_MINUTES: i64 = 300_000;

fn due_mark(now: Timestamp) -> Timestamp {
    let millis = (now.timestamp_millis() / FIVE_MINUTES + 2) * FIVE_MINUTES;
    Timestamp::from_timestamp_millis(millis).unwrap()
}

async fn rows(central: &Runtime, sql: &'static str, args: Vec<SqlValue>) -> Vec<Vec<SqlValue>> {
    central.read(Statement { sql, args }).await.unwrap().rows
}

fn string(value: &SqlValue) -> String {
    match value {
        SqlValue::Text(text) => text.clone(),
        other => panic!("expected text, got {other:?}"),
    }
}

fn number(value: &SqlValue) -> i64 {
    match value {
        SqlValue::Integer(number) => number.get(),
        other => panic!("expected an integer, got {other:?}"),
    }
}

async fn execute(central: &Runtime, sql: &'static str, args: Vec<SqlValue>) {
    let outcome = central
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement { sql, args },
                expect: RowExpectation::Any,
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(
        matches!(outcome, BatchOutcome::Applied { .. }),
        "{sql}: {outcome:?}"
    );
}

/// Registers `target` as a live session, unless the fixture already registered it.
async fn register_live(central: &Runtime, target: &SessionRef, number_key: u32) {
    let registered = rows(
        central,
        "SELECT COUNT(*) FROM actor_machine_sessions WHERE current_machine_id=? AND current_agent_session_id=?",
        vec![text(&target.machine_id), text(&target.session_id)],
    )
    .await;
    if number(&registered[0][0]) > 0 {
        return;
    }
    let stamp = "2030-01-01T00:00:00.000Z";
    let central_id = format!("019bc1c0-0000-7000-8000-{number_key:012x}");
    let central_id = central_id.as_str();
    let existing = rows(
        central,
        "SELECT workspace_id FROM directory_workspaces ORDER BY workspace_id LIMIT 1",
        vec![],
    )
    .await;
    let workspace = match existing.as_slice() {
        [row] => string(&row[0]),
        _ => {
            let workspace = "019f0000-0000-7000-8000-00000000d001".to_owned();
            execute(central, "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?,'S4a fixture workspace','active',?,?)", vec![text(&workspace), text(stamp), text(stamp)]).await;
            workspace
        }
    };
    let enrolled = rows(
        central,
        "SELECT approval_id FROM login_machine_approvals WHERE machine_id=? AND state='enrolled' ORDER BY created_at DESC LIMIT 1",
        vec![text(&target.machine_id)],
    )
    .await;
    let enrollment_id = match enrolled.as_slice() {
        [row] => string(&row[0]),
        _ => format!("019f0000-0000-7000-8000-0000000e{number_key:04x}"),
    };
    execute(central, "INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) VALUES (?,'session',?,?)", vec![text(central_id), text(stamp), text(stamp)]).await;
    execute(central, "INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?1,?2,?3,?4,?2,?3,?4,1,?5,'codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','unconfirmed','active',?6,?7,?8)",
        vec![text(central_id), text(&target.machine_id), text(&enrollment_id), text(&target.session_id), text(&workspace), text(stamp), text(stamp), text(stamp)]).await;
}

/// A one-shot wake for `target` due at `due`, sent by the target itself.
async fn send_once(
    fixture: &Fixture,
    central: &Runtime,
    target: &SessionRef,
    key: u32,
    due: Timestamp,
) -> WakeId {
    let created = command(
        fixture,
        central,
        target,
        json!({
            "kind": "send", "operationId": format!("019f0000-0000-7000-8000-0000000f{key:04x}"),
            "target": target, "timing": {"kind": "at", "at": due}, "expiry": {"kind": "none"},
            "text": "check the build", "deliveryMode": "auto", "onExisting": "refuse",
        }),
    )
    .await;
    let WakeAnswer::Created { wake_id, .. } = created else {
        panic!("expected a created wake, got {created:?}");
    };
    wake_id
}

fn other_session(target: &SessionRef, name: &str) -> SessionRef {
    SessionRef {
        machine_id: target.machine_id.clone(),
        session_id: name.parse().unwrap(),
    }
}

async fn offers(central: &Runtime, wake_id: &WakeId) -> i64 {
    let found = rows(
        central,
        "SELECT COUNT(*) FROM mail_messages WHERE message_kind='wake' AND json_extract(body,'$.wakeId')=?",
        vec![text(wake_id)],
    )
    .await;
    number(&found[0][0])
}

async fn state_json(central: &Runtime, wake_id: &WakeId) -> Value {
    let found = rows(
        central,
        "SELECT state_json FROM automation_wake_deliveries WHERE wake_id=?",
        vec![text(wake_id)],
    )
    .await;
    serde_json::from_str(&string(&found[0][0])).unwrap()
}

async fn attempt_records(central: &Runtime) -> Vec<Vec<SqlValue>> {
    rows(
        central,
        "SELECT machine_kind,subject_key FROM engine_work_attempts WHERE machine_kind IN ('s4a_wake','s4a_wake_delivery','engine_source') ORDER BY machine_kind,subject_key",
        vec![],
    )
    .await
}

/// One S4a operation from `caller` at the fixture's time, answered.
async fn command(
    fixture: &Fixture,
    central: &Runtime,
    caller: &SessionRef,
    operation: Value,
) -> WakeAnswer {
    let _: bool = central
        .control("clock", &now(fixture).timestamp_millis())
        .await
        .unwrap();
    let reply: Result<WakeCommandReply, StoreFailure> = central
        .control(
            "s4a-wake-command",
            &WakeCommand {
                caller: WakeActor::Session {
                    session: caller.clone(),
                },
                operation: serde_json::from_value(operation).unwrap(),
            },
        )
        .await
        .unwrap();
    match reply.unwrap().result {
        WakeResult::Answered(answer) => answer,
        WakeResult::Failed(error) => panic!("expected an answer, got {error:?}"),
    }
}

/// The wake's delivery: its id, state, attempt count and current wake mail message.
async fn delivery(central: &Runtime, wake_id: &WakeId) -> (String, String, i64, MessageId) {
    let found = rows(
        central,
        "SELECT delivery_id,state,attempt_count,mail_message_id FROM automation_wake_deliveries WHERE wake_id=?",
        vec![text(wake_id)],
    )
    .await;
    let [row] = found.as_slice() else {
        panic!("expected one delivery, found {found:?}");
    };
    (
        string(&row[0]),
        string(&row[1]),
        number(&row[2]),
        string(&row[3]).parse().unwrap(),
    )
}

#[tokio::test]
async fn a_router_with_no_socket_is_retried_once_at_the_next_mark_then_retired_with_no_offer() {
    // Arrange: a live target whose Router holds no socket, and a one-shot wake.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let due = due_mark(now(&fixture));
    let wake_id = send_once(&fixture, &central, &target, 1, due).await;

    let minutes = |count| due + chrono::Duration::minutes(count);

    // Act: attempt 1 and its retry at the next mark both find no socket for the Router.
    set_now(&fixture, due);
    let fired = central.after_event().await.unwrap();
    let first = state_json(&central, &wake_id).await;
    set_now(&fixture, minutes(5));
    central.after_event().await.unwrap();

    // Assert: one fire, a retry, then retired; no offer was ever queued.
    assert_eq!(fired.wakes_fired, 1);
    assert_eq!(
        (&first["state"], &first["attempt"]),
        (&json!("retryable"), &json!(1))
    );
    assert_eq!(
        state_json(&central, &wake_id).await,
        json!({"state": "retired", "attempt": 2, "reason": "machineNotConnected"})
    );
    assert_eq!(offers(&central, &wake_id).await, 0);
    let (delivery_id, ..) = delivery(&central, &wake_id).await;
    let due_rows = rows(
        &central,
        "SELECT COUNT(*) FROM engine_due_entries WHERE work_kind='s4a_wake_delivery' AND subject_key=?",
        vec![text(&delivery_id)],
    )
    .await;
    assert_eq!(number(&due_rows[0][0]), 0);
    fixture.host.close().await;
}

#[tokio::test]
async fn a_damaged_s4a_wake_and_a_damaged_delivery_charge_only_their_own_records() {
    // Arrange: two healthy wakes and one with damaged timing, all due together, for a Router
    // with no socket; then, retrying, one healthy delivery row is damaged.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    let neighbour = other_session(&target, "neighbour");
    let broken = other_session(&target, "broken");
    register_live(&central, &target, 1).await;
    register_live(&central, &neighbour, 2).await;
    register_live(&central, &broken, 3).await;
    let due = due_mark(now(&fixture));
    let healthy = send_once(&fixture, &central, &target, 2, due).await;
    let retrying = send_once(&fixture, &central, &neighbour, 3, due).await;
    let damaged = send_once(&fixture, &central, &broken, 4, due).await;
    execute(
        &central,
        "UPDATE automation_wakes SET timing_rule='{\"kind\":\"damaged\"}' WHERE wake_id=?",
        vec![text(&damaged)],
    )
    .await;
    set_now(&fixture, due);
    let fired = central.after_event().await.unwrap();
    let after_fire = attempt_records(&central).await;
    let (damaged_delivery, ..) = delivery(&central, &retrying).await;
    execute(&central, "UPDATE automation_wake_deliveries SET state_json='{\"state\":\"invented\"}' WHERE delivery_id=?", vec![text(&damaged_delivery)]).await;

    // Act
    set_now(&fixture, due + chrono::Duration::minutes(5));
    central.after_event().await.unwrap();

    // Assert: the damaged wake fired nothing and the damaged delivery retried nothing, each
    // charged to its own record alone, while the healthy delivery ran its retry.
    assert_eq!(fired.wakes_fired, 2);
    assert_eq!(after_fire, [vec![text("s4a_wake"), text(&damaged)]]);
    let mut expected = vec![
        vec![text("s4a_wake"), text(&damaged)],
        vec![text("s4a_wake_delivery"), text(&damaged_delivery)],
    ];
    expected.sort_by_key(|row| (string(&row[0]), string(&row[1])));
    assert_eq!(attempt_records(&central).await, expected);
    let (_, state, attempts, _) = delivery(&central, &healthy).await;
    assert_eq!((state.as_str(), attempts), ("retired", 2));
    fixture.host.close().await;
}
