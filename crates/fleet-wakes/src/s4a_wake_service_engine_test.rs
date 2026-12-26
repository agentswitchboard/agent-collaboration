//! Engine firing, delivery retries and wake mail settlement against the real migrated Central
//! schema, with the engine due table read back after every step. The offer planner here
//! writes the wake mail row the mail owner's planner would, so a settlement finds it.
use super::*;
use crate::s4a_wake_service::{DeliveryPorts, S4aDueResult, WakeMailOutcome, WakeMailSettlement};
use central_engine_model::{AlarmInputs, DueBatchPolicy};
use central_storage::{GuardedStatement, RowExpectation, SqlValue, Statement};
use fleet_runtime_ports::stored_values::format_utc_millis;
use workspace_ids::{MachineId, MessageId};
use workspace_model::central_mail::{MessageRecord, MessageRefusal};
use workspace_model::s4a_wake_wire::{DeliveryEvidence, WakeDeliveryState};

#[path = "s4a_wake_service_engine_due_test.rs"]
mod due_cases;

#[path = "s4a_wake_service_engine_recovery_test.rs"]
mod recovery_cases;

#[path = "s4a_wake_service_engine_guard_test.rs"]
mod guard_cases;

/// The wake mail row and its 24-hour expiry entry, as the mail owner's planner writes them.
pub(super) fn offer(
    message: &MessageRecord,
    target_central_session_id: Option<&workspace_ids::CentralSessionId>,
) -> Result<fleet_engine::DueWritePlan, StoreFailure> {
    let text = SqlValue::Text;
    let created = format_utc_millis(message.created_at);
    let ends_at = message.created_at + chrono::Duration::hours(24);
    let window = format_utc_millis(ends_at);
    let expiry = fleet_engine::plan_due_table_change(
        &fleet_engine::DueTableChange::PublishInsertedItem(fleet_engine::DueOwnerTiming::at(
            fleet_engine::DueItemKey {
                kind: fleet_engine::DueKind::SystemMessageExpiry,
                subject: central_engine_model::InstanceKey(message.message_id.to_string()),
            },
            ends_at,
        )?),
        message.created_at,
    )?;
    let body = serde_json::to_string(&message.body).map_err(|_| StoreFailure::Unavailable)?;
    let statements = vec![GuardedStatement {
        statement: Statement {
            sql: "INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,created_at,updated_at,delivery_window_ends_at,target_central_session_id) VALUES (?,'central',?,'target','wake',?,'queued',?,?,?,?)",
            args: vec![
                text(message.message_id.to_string()),
                text(message.target.machine_id.to_string()),
                text(body),
                text(created.clone()),
                text(created),
                text(window),
                target_central_session_id.map_or(SqlValue::Null, |id| text(id.to_string())),
            ],
        },
        expect: RowExpectation::Exactly(1),
    }];
    let mut statements = fleet_engine::DueWritePlan::from(statements);
    statements.append(expiry);
    Ok(statements)
}

pub(super) fn connected(_: &MachineId) -> bool {
    true
}

pub(super) fn disconnected(_: &MachineId) -> bool {
    false
}

/// The ports a delivery sees: the stand-in planners and a Router link that is up or down.
pub(super) fn ports(link: fn(&MachineId) -> bool) -> DeliveryPorts<'static> {
    DeliveryPorts {
        plan_offer: &offer,
        expire_offer: &recovery_cases::expiry,
        machine_connected: if link(&MACHINE.parse().unwrap()) {
            &connected
        } else {
            &disconnected
        },
    }
}

pub(super) fn ms(time: EngineTime) -> i64 {
    time.timestamp_millis()
}

pub(super) async fn fire_with(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    wake_id: &WakeId,
    occurrence: EngineTime,
    link: fn(&MachineId) -> bool,
) -> S4aDueResult {
    let mut tx = lent(connection);
    S4aWakeService::in_transaction(&mut tx)
        .fire_due_wake(
            wake_id,
            occurrence,
            ports(link),
            &mut Context {
                now: occurrence,
                ids,
            },
        )
        .await
        .unwrap()
}

pub(super) async fn fire(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    wake_id: &WakeId,
    occurrence: EngineTime,
) -> S4aDueResult {
    fire_with(connection, ids, wake_id, occurrence, connected).await
}

pub(super) async fn handle(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    delivery: &DeliveryId,
    occurrence: EngineTime,
    link: fn(&MachineId) -> bool,
) -> Result<S4aDueResult, StoreFailure> {
    handle_late(connection, ids, delivery, occurrence, occurrence, link).await
}

/// The delivery's due row at `occurrence`, applied at `now` (a row that ran late).
pub(super) async fn handle_late(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    delivery: &DeliveryId,
    occurrence: EngineTime,
    now: EngineTime,
    link: fn(&MachineId) -> bool,
) -> Result<S4aDueResult, StoreFailure> {
    let mut tx = lent(connection);
    S4aWakeService::in_transaction(&mut tx)
        .handle_due_delivery(delivery, occurrence, ports(link), &mut Context { now, ids })
        .await
}

/// The wake's stored next due time.
pub(super) async fn next_due(connection: &mut SqliteConnection, wake_id: &WakeId) -> EngineTime {
    let stored: String =
        sqlx::query_scalar("SELECT next_due_at FROM automation_wakes WHERE wake_id=?")
            .bind(wake_id.as_str())
            .fetch_one(connection)
            .await
            .unwrap();
    stored.parse().unwrap()
}

pub(super) async fn settle(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    message: &MessageId,
    outcome: WakeMailOutcome,
    now: EngineTime,
) -> WakeMailSettlement {
    let mut tx = lent(connection);
    S4aWakeService::in_transaction(&mut tx)
        .settle_wake_mail(message, outcome, &mut Context { now, ids })
        .await
        .unwrap()
}

pub(super) fn offered(result: S4aDueResult) -> MessageId {
    match result {
        S4aDueResult::Applied {
            offered: Some(ready),
            ..
        } => ready.message_id,
        other @ (S4aDueResult::Stale | S4aDueResult::Applied { offered: None, .. }) => {
            panic!("expected a queued offer, got {other:?}")
        }
    }
}

/// The wake's one delivery: its id, state tag, attempt count, message and retry time.
pub(super) async fn delivery_row(
    connection: &mut SqliteConnection,
    wake_id: &WakeId,
) -> (DeliveryId, String, i64, String, Option<String>) {
    let (id, state, attempts, message, retry): (String, String, i64, String, Option<String>) =
        sqlx::query_as("SELECT delivery_id,state,attempt_count,mail_message_id,next_retry_at FROM automation_wake_deliveries WHERE wake_id=?")
            .bind(wake_id.as_str())
            .fetch_one(connection)
            .await
            .unwrap();
    (id.try_into().unwrap(), state, attempts, message, retry)
}

/// The effective due time of one due-table item, when it has an entry.
pub(super) async fn due(
    connection: &mut SqliteConnection,
    kind: &str,
    subject: &str,
) -> Option<i64> {
    sqlx::query_scalar("SELECT effective_due_ms FROM engine_due_entries WHERE work_kind=? AND entry_role='item' AND subject_key=?")
        .bind(kind)
        .bind(subject)
        .fetch_optional(connection)
        .await
        .unwrap()
}

pub(super) async fn wake_offers(connection: &mut SqliteConnection, wake_id: &WakeId) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM mail_messages WHERE message_kind='wake' AND json_extract(body,'$.wakeId')=?")
        .bind(wake_id.as_str())
        .fetch_one(connection)
        .await
        .unwrap()
}

/// Central's expiry of the offer, as the mail owner writes it: the message is cancelled and its
/// own expiry entry leaves the due table. The delivery is not told.
pub(super) async fn expire_offer(connection: &mut SqliteConnection, message: &str) {
    sqlx::query("UPDATE mail_messages SET state='cancelled', failure_reason='expired24Hours' WHERE message_id=?")
        .bind(message)
        .execute(&mut *connection)
        .await
        .unwrap();
    sqlx::query(
        "DELETE FROM engine_due_entries WHERE work_kind='system_message_expiry' AND subject_key=?",
    )
    .bind(message)
    .execute(&mut *connection)
    .await
    .unwrap();
}

/// A store with the live target and an interval wake due at 10:05 that ends at 11:00.
pub(super) async fn fired_store(ids: &mut Ids) -> (SqliteConnection, WakeId) {
    let mut connection = store().await;
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut connection)
        .await
        .unwrap();
    register(&mut connection, "target", 1).await;
    let reply = run(
        &mut connection,
        ids,
        &as_session("creator"),
        send(1, "target", "check the build"),
        at(0),
    )
    .await;
    let wake_id = created_wake(reply);
    (connection, wake_id)
}

#[tokio::test]
async fn a_due_wake_hands_off_attempt_one_under_an_offer_carrying_its_mode_and_window() {
    // Arrange: an interval wake due at 10:05.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    assert_eq!(
        due(&mut connection, "s4a_wake", wake_id.as_str()).await,
        Some(ms(at(5)))
    );

    // Act
    let fired = fire(&mut connection, &mut ids, &wake_id, at(5)).await;
    let again = fire(&mut connection, &mut ids, &wake_id, at(5)).await;

    // Assert: one delivery in flight under the queued offer, due at that offer's window end;
    // the offer carries the wake's delivery mode; the wake is next due at 10:10.
    assert!(matches!(fired, S4aDueResult::Applied { fired: true, .. }));
    let message = offered(fired);
    let (delivery, state, attempts, mail_message, retry_at) =
        delivery_row(&mut connection, &wake_id).await;
    assert_eq!(
        (state.as_str(), attempts, retry_at),
        ("dispatching", 1, None)
    );
    assert_eq!(mail_message, message.as_str());
    let body: String = sqlx::query_scalar("SELECT body FROM mail_messages WHERE message_id=?")
        .bind(message.as_str())
        .fetch_one(&mut connection)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["delivery"], "queue");
    assert!(body.get("generationGuard").is_none(), "no guard was given");
    assert_eq!(
        due(&mut connection, "s4a_wake", wake_id.as_str()).await,
        Some(ms(at(10)))
    );
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        Some(ms(at(5) + chrono::Duration::hours(24)))
    );
    assert_eq!(again, S4aDueResult::Stale, "an occurrence fires once");
}

#[tokio::test]
async fn a_later_tick_into_the_open_delivery_covers_it_on_the_delivery_row_and_fires_nothing() {
    // Arrange: attempt 1 is still in flight when the 10:10 tick comes.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let _ = fire(&mut connection, &mut ids, &wake_id, at(5)).await;

    // Act
    let covered = fire(&mut connection, &mut ids, &wake_id, at(10)).await;

    // Assert: no new delivery fired, and the delivery row covers what the wake says it does.
    assert_eq!(
        covered,
        S4aDueResult::Applied {
            offered: None,
            fired: false
        }
    );
    let (delivery_covers, link): (String, String) = sqlx::query_as(
        "SELECT d.covered_through_at, json_extract(w.delivery_link_json,'$.coveredThroughAt') FROM automation_wake_deliveries d JOIN automation_wakes w ON w.wake_id=d.wake_id WHERE d.wake_id=?",
    )
    .bind(wake_id.as_str())
    .fetch_one(&mut connection)
    .await
    .unwrap();
    assert_eq!(delivery_covers, "2026-12-02T10:10:00.000Z");
    assert_eq!(link.parse::<EngineTime>().unwrap(), at(10));
    assert_eq!(wake_offers(&mut connection, &wake_id).await, 1);
}

#[tokio::test]
async fn the_session_hand_over_accepts_the_delivery_once_and_clears_its_window() {
    // Arrange
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    let seen = WakeMailOutcome::Seen {
        completed_at: at(6),
    };

    // Act
    let first = settle(&mut connection, &mut ids, &message, seen, at(6)).await;
    let repeat = settle(&mut connection, &mut ids, &message, seen, at(7)).await;

    // Assert
    assert_eq!(
        (first, repeat),
        (WakeMailSettlement::Advanced, WakeMailSettlement::Unchanged)
    );
    let (delivery, state, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(state, "accepted");
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        None
    );
}

#[tokio::test]
async fn router_custody_holds_the_delivery_in_flight_with_no_window_left_to_wait_on() {
    // Arrange: the Router took the offer into its inbox.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    sqlx::query("UPDATE mail_messages SET state='delivered' WHERE message_id=?")
        .bind(message.as_str())
        .execute(&mut connection)
        .await
        .unwrap();

    // Act
    let held = settle(
        &mut connection,
        &mut ids,
        &message,
        WakeMailOutcome::Delivered,
        at(6),
    )
    .await;

    // Assert
    assert_eq!(held, WakeMailSettlement::Held);
    let (delivery, state, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(state, "dispatching");
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        None
    );
}

#[tokio::test]
async fn a_retryable_refusal_retries_once_under_a_new_message_then_retires() {
    // Arrange: attempt 1 is refused because the session cannot be steered now.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let first = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    let cannot_steer = WakeMailOutcome::Refused(MessageRefusal::CannotSteer);
    assert_eq!(
        settle(&mut connection, &mut ids, &first, cannot_steer, at(6)).await,
        WakeMailSettlement::Advanced
    );
    let (delivery, state, attempts, _, retry_at) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!((state.as_str(), attempts), ("retryable", 1));
    assert_eq!(retry_at.as_deref(), Some("2026-12-02T10:10:00.000Z"));
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        Some(ms(at(10)))
    );

    // Act: the retry is due at the next five-minute mark.
    let retried = handle(&mut connection, &mut ids, &delivery, at(10), connected)
        .await
        .unwrap();
    assert!(matches!(
        retried,
        S4aDueResult::Applied { fired: false, .. }
    ));
    let second = offered(retried);
    let late_seen = settle(
        &mut connection,
        &mut ids,
        &first,
        WakeMailOutcome::Seen {
            completed_at: at(11),
        },
        at(11),
    )
    .await;
    let refused_again = settle(&mut connection, &mut ids, &second, cannot_steer, at(12)).await;

    // Assert: attempt 2 runs under its own message; attempt 1's late outcome is fenced; a
    // second retryable refusal retires the delivery with nothing left due.
    assert_ne!(first, second);
    assert_eq!(late_seen, WakeMailSettlement::NoDelivery);
    assert_eq!(refused_again, WakeMailSettlement::Advanced);
    let (_, state, attempts, message, retry_at) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!((state.as_str(), attempts, retry_at), ("retired", 2, None));
    assert_eq!(message, second.as_str());
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        None
    );
}

#[tokio::test]
async fn an_expired_offer_leaves_the_delivery_uncertain_and_reconcile_reads_the_mail_evidence() {
    // Arrange: Central expires the offer and its follow-up step runs.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    expire_offer(&mut connection, message.as_str()).await;
    let creator = as_session("creator");

    // Act: the expiry step runs; then the owner reconciles.
    let expired = settle(
        &mut connection,
        &mut ids,
        &message,
        WakeMailOutcome::Expired,
        at(6),
    )
    .await;
    let (delivery, state, ..) = delivery_row(&mut connection, &wake_id).await;
    let reconciled = answer(
        run(
            &mut connection,
            &mut ids,
            &creator,
            operation(json!({"kind": "deliveryReconcile", "operationId": op_id(40), "deliveryId": delivery})),
            at(7),
        )
        .await,
    );

    // Assert: the lost result is uncertain, and a reconcile with no hand-over finds none.
    assert_eq!(
        (expired, state.as_str()),
        (WakeMailSettlement::Advanced, "uncertain")
    );
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        None
    );
    let WakeAnswer::DeliveryReconciled(reconciliation) = reconciled else {
        panic!("expected a reconciliation, got {reconciled:?}");
    };
    assert_eq!(reconciliation.evidence(), &DeliveryEvidence::NoEvidence {});
    assert_eq!(reconciliation.state(), WakeDeliveryState::Uncertain);
}

#[tokio::test]
async fn a_repeating_wake_with_an_uncertain_delivery_fires_a_new_delivery_at_the_next_due_time() {
    // Arrange: a repeating wake fires at 10:05 and its first delivery becomes uncertain.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let first_message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    expire_offer(&mut connection, first_message.as_str()).await;
    assert_eq!(
        settle(
            &mut connection,
            &mut ids,
            &first_message,
            WakeMailOutcome::Expired,
            at(6),
        )
        .await,
        WakeMailSettlement::Advanced
    );
    let (first_delivery, state, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(state, "uncertain");

    // Act: the repeating wake reaches its next due time at 10:10.
    let next_fire = fire(&mut connection, &mut ids, &wake_id, at(10)).await;

    // Assert: a new delivery and message are created; the old uncertain delivery is marked to
    // discard on a known failure and stays inspectable beside the new one.
    let second_message = match next_fire {
        S4aDueResult::Applied {
            fired: true,
            offered: Some(ready),
        } => ready.message_id,
        other @ (S4aDueResult::Stale | S4aDueResult::Applied { .. }) => panic!(
            "expected a second delivery to fire at 10:10 while the first is uncertain, got {other:?}"
        ),
    };
    assert_ne!(second_message, first_message);
    let deliveries: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT delivery_id, state, state_json FROM automation_wake_deliveries WHERE wake_id=? ORDER BY delivery_id",
    )
    .bind(wake_id.as_str())
    .fetch_all(&mut connection)
    .await
    .unwrap();
    assert_eq!(deliveries.len(), 2, "{deliveries:?}");
    assert_eq!(deliveries[0].0, first_delivery.as_str());
    assert_eq!(deliveries[0].1, "uncertain");
    assert!(
        deliveries[0].2.contains("\"discardOnFailure\":true"),
        "superseded uncertain delivery must be marked discard_on_failure=true: {}",
        deliveries[0].2
    );
    assert_eq!(deliveries[1].1, "dispatching");
}

#[tokio::test]
async fn a_reconcile_makes_an_unsettled_expired_offer_uncertain_first() {
    // Arrange: the offer expired, but the delivery never heard (its step did not run).
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    expire_offer(&mut connection, message.as_str()).await;
    let (delivery, state, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(state, "dispatching");

    // Act
    let reconciled = answer(
        run(
            &mut connection,
            &mut ids,
            &as_session("creator"),
            operation(json!({"kind": "deliveryReconcile", "operationId": op_id(41), "deliveryId": delivery})),
            at(8),
        )
        .await,
    );

    // Assert: never stuck behind the step that did not run.
    let WakeAnswer::DeliveryReconciled(reconciliation) = reconciled else {
        panic!("expected a reconciliation, got {reconciled:?}");
    };
    assert_eq!(reconciliation.state(), WakeDeliveryState::Uncertain);
    let (_, state, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(state, "uncertain");
}

#[tokio::test]
async fn the_due_table_matches_active_paused_retryable_and_in_flight_s4a_owner_rows() {
    // Arrange: a retryable delivery, a delivery in flight under a queued offer, a paused wake
    // with an end, and an in-flight delivery whose offer expired unheard.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    let refusal = WakeMailOutcome::Refused(MessageRefusal::AmbiguousSession);
    settle(&mut connection, &mut ids, &message, refusal, at(6)).await;
    register(&mut connection, "other", 2).await;
    let paused = created_wake(
        run(
            &mut connection,
            &mut ids,
            &as_session("creator"),
            send(2, "other", "later"),
            at(6),
        )
        .await,
    );
    let pause = operation(json!({"kind": "pause", "operationId": op_id(43), "wakeId": paused}));
    let _ = answer(
        run(
            &mut connection,
            &mut ids,
            &as_session("creator"),
            pause,
            at(7),
        )
        .await,
    );
    register(&mut connection, "third", 3).await;
    let in_flight = created_wake(
        run(
            &mut connection,
            &mut ids,
            &as_session("creator"),
            send(3, "third", "soon"),
            at(7),
        )
        .await,
    );
    let first_due = next_due(&mut connection, &in_flight).await;
    let third = offered(fire(&mut connection, &mut ids, &in_flight, first_due).await);
    expire_offer(&mut connection, third.as_str()).await;
    let alarm = AlarmInputs {
        now: at(8),
        earliest_on_grid_due: None,
    };

    // Act
    let differences = fleet_engine::compare_due_table(
        &mut lent(&mut connection),
        at(120),
        50,
        alarm,
        &DueBatchPolicy::DEFAULT,
    )
    .await
    .unwrap();

    // Assert
    assert!(differences.is_empty(), "{differences:?}");
}
