//! S4a wakes through Central's real alarm and receipt path on the native host: a wake made by
//! the S4a service fires from the engine alarm, its wake offer reaches the Router, and the
//! Router's receipts settle the delivery. No mail row is seeded by hand.
use super::super::{Statement, support::*};
use super::engine_probe_support::{Runtime, raw, runtime};
use central_storage::SqlValue;
use fleet_contracts::mail_link::MailReceiptSettlement;
use router_clock::RuntimeClock;
use serde_json::{Value, json};
use workspace_ids::{MessageId, SessionRef, WakeId};
use workspace_model::Timestamp;
use workspace_model::central_mail::ReceiptKind;
use workspace_model::s4a_wake_wire::{
    DeliveryEvidence, WakeActor, WakeAnswer, WakeCommand, WakeDeliveryState, WakeResult,
};

#[path = "s4a_wake_firing/retry_and_isolation.rs"]
mod retry_and_isolation;

#[path = "s4a_wake_firing/handoff_gates.rs"]
mod handoff_gates;

#[path = "s4a_wake_firing/expiry_and_lifecycle.rs"]
mod expiry_and_lifecycle;

#[path = "s4a_wake_firing/custody_and_window_end.rs"]
mod custody_and_window_end;

const FIVE_MINUTES: i64 = 300_000;

/// The fixture machine's live link to Central, as a welcomed socket registers it; dropping it
/// disconnects the Router.
pub(super) async fn connect(fixture: &Fixture) -> collaboration_central_tokio::FixtureMachineLink {
    let caller = fixture.fresh_caller(&fixture.caller).await;
    collaboration_central_tokio::FixtureMachineLink::hold(&fixture.host, caller.connection())
}

/// The delivery's due-table entry: its effective due time, when it has one.
pub(super) async fn delivery_due(central: &Runtime, delivery_id: &str) -> Vec<Vec<SqlValue>> {
    rows(
        central,
        "SELECT effective_due_ms FROM engine_due_entries WHERE work_kind='s4a_wake_delivery' AND entry_role='item' AND subject_key=?",
        vec![text(delivery_id)],
    )
    .await
}

/// How many wake offers Central queued for `wake_id`.
pub(super) async fn offers(central: &Runtime, wake_id: &WakeId) -> i64 {
    let found = rows(
        central,
        "SELECT COUNT(*) FROM mail_messages WHERE message_kind='wake' AND json_extract(body,'$.wakeId')=?",
        vec![text(wake_id)],
    )
    .await;
    number(&found[0][0])
}

/// The delivery machine's whole stored state.
pub(super) async fn delivery_state(central: &Runtime, wake_id: &WakeId) -> Value {
    let found = rows(
        central,
        "SELECT state_json FROM automation_wake_deliveries WHERE wake_id=?",
        vec![text(wake_id)],
    )
    .await;
    serde_json::from_str(&string(&found[0][0])).unwrap()
}

/// The second five-minute mark after `now`: a due time on the grid, safely in the future.
pub(super) fn due_mark(now: Timestamp) -> Timestamp {
    let millis = (now.timestamp_millis() / FIVE_MINUTES + 2) * FIVE_MINUTES;
    Timestamp::from_timestamp_millis(millis).unwrap()
}

pub(super) fn minutes(at: Timestamp, count: i64) -> Timestamp {
    at + chrono::Duration::minutes(count)
}

/// Registers `target` as a live session, as session registration would, unless the fixture
/// already registered a session at that address.
pub(super) async fn register_live(central: &Runtime, target: &SessionRef, number: u32) {
    let registered = rows(
        central,
        "SELECT COUNT(*) FROM actor_machine_sessions WHERE current_machine_id=? AND current_agent_session_id=?",
        vec![text(&target.machine_id), text(&target.session_id)],
    )
    .await;
    if number_of(&registered) > 0 {
        return;
    }
    let stamp = "2030-01-01T00:00:00.000Z";
    let central_id = format!("019bc1c0-0000-7000-8000-{number:012x}");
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
        _ => format!("019f0000-0000-7000-8000-0000000e{number:04x}"),
    };
    execute(central, "INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) VALUES (?,'session',?,?)", vec![text(&central_id), text(stamp), text(stamp)]).await;
    execute(central, "INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?1,?2,?3,?4,?2,?3,?4,1,?5,'codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','unconfirmed','active',?6,?7,?8)",
        vec![text(&central_id), text(&target.machine_id), text(&enrollment_id), text(&target.session_id), text(&workspace), text(stamp), text(stamp), text(stamp)]).await;
}

pub(super) fn operation_id(number: u32) -> String {
    format!("019f0000-0000-7000-8000-0000000f{number:04x}")
}

/// One S4a operation from `caller`, answered.
pub(super) async fn command(
    central: &Runtime,
    caller: &SessionRef,
    operation: Value,
) -> WakeAnswer {
    let reply = central
        .execute_s4a_wake_command(WakeCommand {
            caller: WakeActor::Session {
                session: caller.clone(),
            },
            operation: serde_json::from_value(operation).unwrap(),
        })
        .await
        .unwrap();
    match reply.result {
        WakeResult::Answered(answer) => answer,
        WakeResult::Failed(error) => panic!("expected an answer, got {error:?}"),
    }
}

/// A one-shot wake for `target`, due at `due`.
pub(super) async fn send_once(
    central: &Runtime,
    target: &SessionRef,
    number: u32,
    due: Timestamp,
) -> WakeId {
    let answer = command(
        central,
        target,
        json!({
            "kind": "send", "operationId": operation_id(number), "target": target,
            "timing": {"kind": "at", "at": due}, "expiry": {"kind": "none"},
            "text": "check the build", "deliveryMode": "auto", "onExisting": "refuse",
        }),
    )
    .await;
    let WakeAnswer::Created { wake_id, .. } = answer else {
        panic!("expected a created wake, got {answer:?}");
    };
    wake_id
}

pub(super) async fn rows(
    central: &Runtime,
    sql: &'static str,
    args: Vec<SqlValue>,
) -> Vec<Vec<SqlValue>> {
    central
        .runtime()
        .statement_host()
        .read(Statement { sql, args })
        .await
        .unwrap()
        .rows
}

pub(super) fn string(value: &SqlValue) -> String {
    match value {
        SqlValue::Text(text) => text.clone(),
        other => panic!("expected text, got {other:?}"),
    }
}

pub(super) fn number(value: &SqlValue) -> i64 {
    match value {
        SqlValue::Integer(number) => number.get(),
        other => panic!("expected an integer, got {other:?}"),
    }
}

fn number_of(rows: &[Vec<SqlValue>]) -> i64 {
    number(&rows[0][0])
}

/// Runs one fixture statement and names it when it is not applied.
async fn execute(central: &Runtime, sql: &'static str, args: Vec<SqlValue>) {
    let outcome = central
        .runtime()
        .statement_host()
        .run_batch(central_storage::StatementBatch {
            statements: vec![central_storage::GuardedStatement {
                statement: Statement { sql, args },
                expect: central_storage::RowExpectation::Any,
            }],
            alarm: central_storage::AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(
        matches!(outcome, central_storage::BatchOutcome::Applied { .. }),
        "{sql}: {outcome:?}"
    );
}

/// The wake's delivery: its id, state, attempt count and current wake mail message.
pub(super) async fn delivery(
    central: &Runtime,
    wake_id: &WakeId,
) -> (String, String, i64, MessageId) {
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

/// The wake mail message's state in Central's mail store.
pub(super) async fn mail_state(central: &Runtime, message: &MessageId) -> Vec<Vec<SqlValue>> {
    rows(
        central,
        "SELECT message_kind,state,failure_reason FROM mail_messages WHERE message_id=?",
        vec![text(message)],
    )
    .await
}

pub(super) async fn receipt(
    fixture: &Fixture,
    central: &Runtime,
    message: &MessageId,
    receipt: ReceiptKind,
) -> MailReceiptSettlement {
    // The Router's connection is renewed as the fixture's clock moves past its authority.
    let caller = fixture.fresh_caller(&fixture.caller).await;
    crate::workspace_requests::support::settle_one_receipt(
        central,
        &caller.connection().attachment(),
        message,
        receipt,
    )
    .await
    .unwrap()
}

pub(super) async fn legacy_receipt(
    fixture: &Fixture,
    central: &Runtime,
    message: &MessageId,
    receipt: ReceiptKind,
) -> MailReceiptSettlement {
    let caller = fixture.fresh_caller(&fixture.caller).await;
    crate::workspace_requests::support::settle_one_receipt(
        central,
        &caller.connection().attachment(),
        message,
        fleet_mail::MailReceiptPayload {
            kind: receipt,
            target_generation: None,
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn a_fired_s4a_wake_reaches_the_router_and_its_hand_over_settles_the_delivery_accepted() {
    // Arrange: a live, connected target and a one-shot wake due at the next mark but one.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let _link = connect(&fixture).await;
    let due = due_mark(fixture.clock.utc_now());
    let wake_id = send_once(&central, &target, 1, due).await;

    // Act: Central's alarm fires the wake; the Router holds the offer, then hands it over.
    fixture.set_utc(due).await;
    let fired = central.after_event().await.unwrap();
    let (delivery_id, dispatched, attempt, message) = delivery(&central, &wake_id).await;
    let queued = mail_state(&central, &message).await;
    let body = rows(
        &central,
        "SELECT json_extract(body,'$.delivery') FROM mail_messages WHERE message_id=?",
        vec![text(&message)],
    )
    .await;
    let window_due = delivery_due(&central, &delivery_id).await;
    let custody = receipt(
        &fixture,
        &central,
        &message,
        ReceiptKind::Delivered { arrived_at: due },
    )
    .await;
    let (_, held, ..) = delivery(&central, &wake_id).await;
    let held_due = delivery_due(&central, &delivery_id).await;
    let completed_at = minutes(due, 1);
    let hand_over = receipt(
        &fixture,
        &central,
        &message,
        ReceiptKind::Seen { completed_at },
    )
    .await;

    // Assert: one attempt in flight under a queued wake offer carrying the wake's mode and due
    // at its window end; custody settles nothing but leaves no window to wait on; the
    // hand-over accepts the delivery and the wake sees it.
    assert_eq!(fired.work.wakes_fired, 1);
    assert_eq!((dispatched.as_str(), attempt), ("dispatching", 1));
    assert_eq!(queued, [vec![text("wake"), text("queued"), SqlValue::Null]]);
    assert_eq!(body, [vec![text("auto")]]);
    let window = (due + chrono::Duration::hours(24)).timestamp_millis();
    let window_due: Vec<i64> = window_due.iter().map(|row| number(&row[0])).collect();
    assert_eq!(window_due, [window]);
    assert_eq!(
        (custody, held.as_str()),
        (MailReceiptSettlement::Applied, "dispatching")
    );
    assert!(held_due.is_empty(), "{held_due:?}");
    assert_eq!(hand_over, MailReceiptSettlement::Applied);
    let (_, accepted, ..) = delivery(&central, &wake_id).await;
    assert_eq!(accepted, "accepted");
    let shown = command(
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

#[tokio::test]
async fn an_expired_s4a_offer_leaves_the_delivery_uncertain_until_reconcile_and_discard() {
    // Arrange: a fired wake whose offer the connected Router never answers.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let _link = connect(&fixture).await;
    let due = due_mark(fixture.clock.utc_now());
    let wake_id = send_once(&central, &target, 2, due).await;
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    let (delivery_id, _, _, message) = delivery(&central, &wake_id).await;

    // Act: Central expires the unanswered offer after its 24-hour window.
    fixture.set_utc(due + chrono::Duration::hours(24)).await;
    central.after_event().await.unwrap();
    let expired = mail_state(&central, &message).await;
    let (_, state, ..) = delivery(&central, &wake_id).await;
    let reconciled = command(
        &central,
        &target,
        json!({
            "kind": "deliveryReconcile", "operationId": operation_id(3), "deliveryId": delivery_id,
        }),
    )
    .await;
    let discarded = command(
        &central,
        &target,
        json!({
            "kind": "deliveryDiscard", "operationId": operation_id(4), "deliveryId": delivery_id,
        }),
    )
    .await;

    // Assert: the hand-off's result is lost, reconcile finds no session evidence, and the
    // owner of the wake can give it up as possibly delivered.
    assert_eq!(
        expired,
        [vec![
            text("wake"),
            text("cancelled"),
            text("expired24Hours")
        ]]
    );
    assert_eq!(state, "uncertain");
    let WakeAnswer::DeliveryReconciled(reconciliation) = reconciled else {
        panic!("expected a reconciliation, got {reconciled:?}");
    };
    assert_eq!(reconciliation.evidence(), &DeliveryEvidence::NoEvidence {});
    assert_eq!(reconciliation.state(), WakeDeliveryState::Uncertain);
    assert!(
        matches!(
            discarded,
            WakeAnswer::DeliveryDiscarded {
                possibly_delivered: true,
                ..
            }
        ),
        "{discarded:?}"
    );
    fixture.host.close().await;
}
