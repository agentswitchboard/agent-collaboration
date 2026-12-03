//! Engine firing, delivery retries and wake mail settlement against the real migrated Central
//! schema, with the engine due table read back after every step. The offer planner here
//! writes the wake mail row the mail owner's planner would, so a settlement finds it.
use super::*;
use crate::s4a_wake_service::{S4aDueResult, WakeMailOutcome, WakeMailSettlement};
use central_engine_model::{AlarmInputs, DueBatchPolicy};
use central_storage::{GuardedStatement, RowExpectation, SqlValue, Statement};
use fleet_runtime_ports::stored_values::format_utc_millis;
use workspace_ids::MessageId;
use workspace_model::central_mail::{MessageRecord, MessageRefusal};
use workspace_model::s4a_wake_wire::{DeliveryEvidence, WakeDeliveryState};

/// The wake mail row and its 24-hour expiry entry, as the mail owner's planner writes them.
fn offer(message: &MessageRecord) -> Result<Vec<GuardedStatement>, StoreFailure> {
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
    let mut statements = vec![GuardedStatement {
        statement: Statement {
            sql: "INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,created_at,updated_at,delivery_window_ends_at) VALUES (?,'central',?,'target','wake',?,'queued',?,?,?)",
            args: vec![
                text(message.message_id.to_string()),
                text(message.target.machine_id.to_string()),
                text(serde_json::to_string(&message.body).map_err(|_| StoreFailure::Unavailable)?),
                text(created.clone()),
                text(created),
                text(window),
            ],
        },
        expect: RowExpectation::Exactly(1),
    }];
    statements.extend(expiry);
    Ok(statements)
}

fn ms(time: EngineTime) -> i64 {
    time.timestamp_millis()
}

async fn fire(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    wake_id: &WakeId,
    occurrence: EngineTime,
) -> S4aDueResult {
    let mut tx = lent(connection);
    S4aWakeService::in_transaction(&mut tx)
        .fire_due_wake(
            wake_id,
            occurrence,
            &offer,
            &mut Context {
                now: occurrence,
                ids,
            },
        )
        .await
        .unwrap()
}

async fn retry(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    delivery: &DeliveryId,
    occurrence: EngineTime,
) -> S4aDueResult {
    let mut tx = lent(connection);
    S4aWakeService::in_transaction(&mut tx)
        .retry_due_delivery(
            delivery,
            occurrence,
            &offer,
            &mut Context {
                now: occurrence,
                ids,
            },
        )
        .await
        .unwrap()
}

async fn settle(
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

fn offered(result: S4aDueResult) -> MessageId {
    match result {
        S4aDueResult::Applied {
            offered: Some(ready),
        } => ready.message_id,
        other @ (S4aDueResult::Stale | S4aDueResult::Applied { offered: None }) => {
            panic!("expected a queued offer, got {other:?}")
        }
    }
}

/// The wake's one delivery: its id, state tag, attempt count, message and retry time.
async fn delivery_row(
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
async fn due(connection: &mut SqliteConnection, kind: &str, subject: &str) -> Option<i64> {
    sqlx::query_scalar("SELECT effective_due_ms FROM engine_due_entries WHERE work_kind=? AND entry_role='item' AND subject_key=?")
        .bind(kind)
        .bind(subject)
        .fetch_optional(connection)
        .await
        .unwrap()
}

async fn mail_count(connection: &mut SqliteConnection, message: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM mail_messages WHERE message_id=? AND message_kind='wake' AND state='queued'")
        .bind(message)
        .fetch_one(connection)
        .await
        .unwrap()
}

async fn fired_store(ids: &mut Ids) -> (SqliteConnection, WakeId) {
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
async fn a_due_wake_fires_attempt_one_queues_its_offer_and_moves_its_due_entry() {
    // Arrange: an interval wake due at 10:05.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    assert_eq!(
        due(&mut connection, "s4a_wake", wake_id.as_str()).await,
        Some(ms(at(5)))
    );

    // Act
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    let again = fire(&mut connection, &mut ids, &wake_id, at(5)).await;

    // Assert: one delivery in flight under the queued offer; the wake is next due at 10:10.
    let (delivery, state, attempts, mail_message, retry_at) =
        delivery_row(&mut connection, &wake_id).await;
    assert_eq!(
        (state.as_str(), attempts, retry_at),
        ("dispatching", 1, None)
    );
    assert_eq!(mail_message, message.as_str());
    assert_eq!(mail_count(&mut connection, message.as_str()).await, 1);
    assert_eq!(
        due(&mut connection, "s4a_wake", wake_id.as_str()).await,
        Some(ms(at(10)))
    );
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        None
    );
    assert_eq!(again, S4aDueResult::Stale, "an occurrence fires once");
}

#[tokio::test]
async fn the_session_hand_over_accepts_the_delivery_once() {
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
    let (_, state, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(state, "accepted");
    let link: String =
        sqlx::query_scalar("SELECT delivery_link_json FROM automation_wakes WHERE wake_id=?")
            .bind(wake_id.as_str())
            .fetch_one(&mut connection)
            .await
            .unwrap();
    assert!(
        link.contains("accepted"),
        "the wake sees its delivery accepted: {link}"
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
    let second = offered(retry(&mut connection, &mut ids, &delivery, at(10)).await);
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
    // Arrange: two fired wakes. Central expires the first offer and its step runs; the second
    // offer expires but its step never runs (a crash between the two commits).
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    sqlx::query("UPDATE mail_messages SET state='cancelled', failure_reason='expired24Hours' WHERE message_id=?")
        .bind(message.as_str())
        .execute(&mut connection)
        .await
        .unwrap();
    let creator = as_session("creator");

    // Act: the expiry step runs; then the session's late hand-over evidence appears.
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
    let WakeAnswer::DeliveryReconciled(reconciliation) = reconciled else {
        panic!("expected a reconciliation, got {reconciled:?}");
    };
    assert_eq!(reconciliation.evidence(), &DeliveryEvidence::NoEvidence {});
    assert_eq!(reconciliation.state(), WakeDeliveryState::Uncertain);
}

#[tokio::test]
async fn a_reconcile_makes_an_unsettled_expired_offer_uncertain_first() {
    // Arrange: the offer expired, but the delivery never heard (its step did not run).
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    sqlx::query("UPDATE mail_messages SET state='cancelled', failure_reason='expired24Hours' WHERE message_id=?")
        .bind(message.as_str())
        .execute(&mut connection)
        .await
        .unwrap();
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
async fn a_paused_wake_reaching_its_end_finishes_on_its_time_limit_and_leaves_the_due_table() {
    // Arrange: a paused wake is due only at its end, 11:00.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let pause = operation(json!({"kind": "pause", "operationId": op_id(42), "wakeId": wake_id}));
    let _ = answer(
        run(
            &mut connection,
            &mut ids,
            &as_session("creator"),
            pause,
            at(1),
        )
        .await,
    );
    assert_eq!(
        due(&mut connection, "s4a_wake", wake_id.as_str()).await,
        Some(ms(at(60)))
    );

    // Act
    let ended = fire(&mut connection, &mut ids, &wake_id, at(60)).await;

    // Assert
    assert_eq!(ended, S4aDueResult::Applied { offered: None });
    let (state, reason): (String, Option<String>) =
        sqlx::query_as("SELECT state,finished_reason FROM automation_wakes WHERE wake_id=?")
            .bind(wake_id.as_str())
            .fetch_one(&mut connection)
            .await
            .unwrap();
    assert_eq!(
        (state.as_str(), reason.as_deref()),
        ("finished", Some("timeLimit"))
    );
    assert_eq!(
        due(&mut connection, "s4a_wake", wake_id.as_str()).await,
        None
    );
}

#[tokio::test]
async fn the_due_table_matches_active_paused_and_retryable_s4a_owner_rows() {
    // Arrange: an active wake, a paused wake with an end, and a retryable delivery.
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
    let now = at(8);
    let alarm = AlarmInputs {
        now,
        last_batch_start: None,
        leftovers_beyond_cap: false,
        earliest_on_grid_due: None,
        earliest_legacy_due: None,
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
