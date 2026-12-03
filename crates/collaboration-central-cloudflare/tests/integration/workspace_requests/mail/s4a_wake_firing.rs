//! An S4a wake through Central's real alarm and receipt path inside the Workerd bundle: the S4a
//! service makes the wake, the Durable Object's alarm fires it and queues its wake offer, and
//! the Router's receipts settle the delivery. No mail row is seeded by hand.
use super::super::{Statement, support::*};
use super::direct_receipt_sequences::apply_fixture_receipt;
use super::engine_probe_support::{Runtime, now, runtime, set_now};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, StatementBatch,
    StoreFailure,
};
use fleet_contracts::mail_link::MailReceiptSettlement;
use serde_json::{Value, json};
use workspace_ids::{MessageId, SessionRef, WakeId};
use workspace_model::Timestamp;
use workspace_model::central_mail::ReceiptKind;
use workspace_model::s4a_wake_wire::{
    WakeActor, WakeAnswer, WakeCommand, WakeCommandReply, WakeDeliveryState, WakeResult,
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
async fn register_live(central: &Runtime, target: &SessionRef) {
    let registered = rows(
        central,
        "SELECT COUNT(*) FROM actor_machine_sessions WHERE machine_id=? AND agent_session_id=?",
        vec![text(&target.machine_id), text(&target.session_id)],
    )
    .await;
    if number(&registered[0][0]) > 0 {
        return;
    }
    let stamp = "2030-01-01T00:00:00.000Z";
    let central_id = "019bc1c0-0000-7000-8000-000000000001";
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
    execute(central, "INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) VALUES (?,'session',?,?)", vec![text(central_id), text(stamp), text(stamp)]).await;
    execute(central, "INSERT INTO actor_machine_sessions (central_session_id,machine_id,enrollment_id,agent_session_id,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?,?,?,?,?,'codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','unconfirmed','active',?,?,?)",
        vec![text(central_id), text(&target.machine_id), text("019f0000-0000-7000-8000-0000000e0001"), text(&target.session_id), text(&workspace), text(stamp), text(stamp), text(stamp)]).await;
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
async fn a_fired_s4a_wake_reaches_the_router_and_its_hand_over_settles_the_delivery_accepted() {
    // Arrange: a live target and a one-shot wake due at the next five-minute mark but one.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target).await;
    let due = due_mark(now(&fixture));
    let created = command(
        &fixture,
        &central,
        &target,
        json!({
            "kind": "send", "operationId": "019f0000-0000-7000-8000-0000000f0001", "target": target,
            "timing": {"kind": "at", "at": due}, "expiry": {"kind": "none"},
            "text": "check the build", "deliveryMode": "auto", "onExisting": "refuse",
        }),
    )
    .await;
    let WakeAnswer::Created { wake_id, .. } = created else {
        panic!("expected a created wake, got {created:?}");
    };

    // Act: the Durable Object's alarm fires the wake; the Router holds, then hands over.
    set_now(&fixture, due);
    let fired = central.after_event().await.unwrap();
    let (delivery_id, dispatched, attempt, message) = delivery(&central, &wake_id).await;
    let queued = rows(
        &central,
        "SELECT message_kind,state FROM mail_messages WHERE message_id=?",
        vec![text(&message)],
    )
    .await;
    let custody = apply_fixture_receipt(
        &fixture,
        &central,
        &message,
        ReceiptKind::Delivered { arrived_at: due },
    )
    .await;
    let (_, held, ..) = delivery(&central, &wake_id).await;
    let completed_at = due + chrono::Duration::minutes(1);
    let hand_over = apply_fixture_receipt(
        &fixture,
        &central,
        &message,
        ReceiptKind::Seen { completed_at },
    )
    .await;

    // Assert: one attempt in flight under the queued wake offer, custody alone settles nothing,
    // and the hand-over accepts the delivery, as the wake's own delivery view shows.
    assert_eq!(fired.wakes_fired, 1);
    assert_eq!((dispatched.as_str(), attempt), ("dispatching", 1));
    assert_eq!(queued, [vec![text("wake"), text("queued")]]);
    assert_eq!(
        (custody, held.as_str()),
        (MailReceiptSettlement::Applied, "dispatching")
    );
    assert_eq!(hand_over, MailReceiptSettlement::Applied);
    let (_, accepted, ..) = delivery(&central, &wake_id).await;
    assert_eq!(accepted, "accepted");
    let shown = command(
        &fixture,
        &central,
        &target,
        json!({"kind": "deliveryShow", "deliveryId": delivery_id}),
    )
    .await;
    let WakeAnswer::DeliveryShown { delivery } = shown else {
        panic!("expected a delivery, got {shown:?}");
    };
    assert_eq!(delivery.state, WakeDeliveryState::Accepted);
    fixture.host.close().await;
}
