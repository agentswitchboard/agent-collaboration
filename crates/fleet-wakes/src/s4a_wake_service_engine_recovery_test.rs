//! A delivery whose offer can no longer answer it on its own: an offer still queued at its
//! window end is expired by the delivery's own due row, in one transaction with the delivery's
//! settlement, and a delivery the Router holds whose hand-over never came back is made
//! uncertain by a reconcile, which later evidence still settles.
use super::*;

/// Central's expiry of a queued wake offer, as the mail owner's planner writes it: the guarded
/// cancel of exactly that queued row, and the removal of its own expiry entry.
pub(super) fn expiry(
    message: &MessageId,
    now: EngineTime,
) -> Result<Vec<GuardedStatement>, StoreFailure> {
    let text = SqlValue::Text;
    let mut statements = vec![GuardedStatement {
        statement: Statement {
            sql: "UPDATE mail_messages SET state='cancelled', failure_reason='expired24Hours', updated_at=? WHERE message_id=? AND state='queued' AND delivery_window_ends_at<=?",
            args: vec![
                text(format_utc_millis(now)),
                text(message.to_string()),
                text(format_utc_millis(now)),
            ],
        },
        expect: RowExpectation::Exactly(1),
    }];
    statements.extend(fleet_engine::plan_due_table_change(
        &fleet_engine::DueTableChange::RemoveItem(fleet_engine::DueItemKey {
            kind: fleet_engine::DueKind::SystemMessageExpiry,
            subject: central_engine_model::InstanceKey(message.to_string()),
        }),
        now,
    )?);
    Ok(statements)
}

async fn mail_row(connection: &mut SqliteConnection, message: &MessageId) -> (String, String) {
    sqlx::query_as(
        "SELECT state, COALESCE(failure_reason,'') FROM mail_messages WHERE message_id=?",
    )
    .bind(message.as_str())
    .fetch_one(connection)
    .await
    .unwrap()
}

async fn delivery_attempts(connection: &mut SqliteConnection) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='s4a_wake_delivery'",
    )
    .fetch_one(connection)
    .await
    .unwrap()
}

async fn reconcile(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    delivery: &DeliveryId,
    number: u16,
    now: EngineTime,
) -> (DeliveryEvidence, WakeDeliveryState) {
    let reconciled = answer(
        run(
            connection,
            ids,
            &as_session("creator"),
            operation(json!({"kind": "deliveryReconcile", "operationId": op_id(number), "deliveryId": delivery})),
            now,
        )
        .await,
    );
    let WakeAnswer::DeliveryReconciled(reconciliation) = reconciled else {
        panic!("expected a reconciliation, got {reconciled:?}");
    };
    (reconciliation.evidence().clone(), reconciliation.state())
}

/// The offer was taken into the Router's custody and the delivery told so.
async fn held_store(ids: &mut Ids) -> (SqliteConnection, WakeId, MessageId, DeliveryId) {
    let (mut connection, wake_id) = fired_store(ids).await;
    let message = offered(fire(&mut connection, ids, &wake_id, at(5)).await);
    sqlx::query("UPDATE mail_messages SET state='delivered' WHERE message_id=?")
        .bind(message.as_str())
        .execute(&mut connection)
        .await
        .unwrap();
    let held = settle(
        &mut connection,
        ids,
        &message,
        WakeMailOutcome::Delivered,
        at(6),
    )
    .await;
    assert_eq!(held, WakeMailSettlement::Held);
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    (connection, wake_id, message, delivery)
}

#[tokio::test]
async fn at_its_window_end_a_still_queued_offer_is_expired_and_its_delivery_made_uncertain() {
    // Arrange: Central's own expiry of the offer never ran, and its expiry entry is gone too.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    let window = at(5) + chrono::Duration::hours(24);
    sqlx::query("DELETE FROM engine_due_entries WHERE work_kind='system_message_expiry'")
        .execute(&mut connection)
        .await
        .unwrap();

    // Act
    let settled = handle(&mut connection, &mut ids, &delivery, window, connected)
        .await
        .unwrap();

    // Assert: one step expired the offer and settled the delivery, with nothing charged.
    assert_eq!(
        settled,
        S4aDueResult::Applied {
            offered: None,
            fired: false
        }
    );
    assert_eq!(
        mail_row(&mut connection, &message).await,
        ("cancelled".to_owned(), "expired24Hours".to_owned())
    );
    let (_, state, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(state, "uncertain");
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        None
    );
    assert_eq!(
        due(&mut connection, "system_message_expiry", message.as_str()).await,
        None
    );
    assert_eq!(delivery_attempts(&mut connection).await, 0);
}

#[tokio::test]
async fn an_offer_row_naming_another_wake_is_corrupt_before_anything_is_expired() {
    // Arrange: the delivery's queued offer is damaged to name another wake.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    let window = at(5) + chrono::Duration::hours(24);
    sqlx::query("UPDATE mail_messages SET body=json_set(body,'$.wakeId','019f0000-0000-7000-8000-0000000000ee') WHERE message_id=?")
        .bind(message.as_str()).execute(&mut connection).await.unwrap();

    // Act
    let result = handle(&mut connection, &mut ids, &delivery, window, connected).await;

    // Assert: the unit fails as damage before any write, so the host rolls back nothing and
    // the offer and its delivery still agree.
    assert!(
        matches!(result, Err(StoreFailure::Corrupt { .. })),
        "{result:?}"
    );
    assert_eq!(
        mail_row(&mut connection, &message).await,
        ("queued".to_owned(), String::new())
    );
    let (_, state, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(state, "dispatching");
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        Some(ms(window))
    );
}

#[tokio::test]
async fn an_offer_whose_body_is_not_json_is_corrupt_not_unavailable() {
    // Arrange: the delivery's queued offer body is damaged to text no JSON reader accepts.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    let window = at(5) + chrono::Duration::hours(24);
    sqlx::query("UPDATE mail_messages SET body='{not json' WHERE message_id=?")
        .bind(message.as_str())
        .execute(&mut connection)
        .await
        .unwrap();

    // Act
    let result = handle(&mut connection, &mut ids, &delivery, window, connected).await;

    // Assert: the damage is this delivery's own, charged to it, never a store outage that
    // would stop the deliveries after it; nothing was written.
    assert!(
        matches!(result, Err(StoreFailure::Corrupt { .. })),
        "{result:?}"
    );
    assert_eq!(
        mail_row(&mut connection, &message).await,
        ("queued".to_owned(), String::new())
    );
    let (_, state, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(state, "dispatching");
}

#[tokio::test]
async fn the_window_end_expiry_also_retires_the_offers_own_expiry_entry() {
    // Arrange: the offer's own expiry entry is still armed at the same window end.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    let window = at(5) + chrono::Duration::hours(24);
    assert_eq!(
        due(&mut connection, "system_message_expiry", message.as_str()).await,
        Some(ms(window))
    );

    // Act
    let _ = handle(&mut connection, &mut ids, &delivery, window, connected)
        .await
        .unwrap();

    // Assert: Central's expiry finds nothing left to expire.
    assert_eq!(
        due(&mut connection, "system_message_expiry", message.as_str()).await,
        None
    );
    let (_, state, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(state, "uncertain");
}

#[tokio::test]
async fn an_offer_expired_but_unheard_settles_at_its_window_end_without_a_reconcile() {
    // Arrange: Central expired the offer, and the step after it did not run.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    let window = at(5) + chrono::Duration::hours(24);
    expire_offer(&mut connection, message.as_str()).await;
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        Some(ms(window))
    );

    // Act
    let settled = handle(&mut connection, &mut ids, &delivery, window, connected)
        .await
        .unwrap();

    // Assert
    assert_eq!(
        settled,
        S4aDueResult::Applied {
            offered: None,
            fired: false
        }
    );
    let (_, state, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(state, "uncertain");
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        None
    );
}

#[tokio::test]
async fn a_reconcile_makes_a_held_delivery_with_no_hand_over_uncertain_and_discard_says_maybe() {
    // Arrange
    let mut ids = Ids(0);
    let (mut connection, wake_id, _, delivery) = held_store(&mut ids).await;

    // Act
    let reconciled = reconcile(&mut connection, &mut ids, &delivery, 60, at(8)).await;
    let (_, promoted, ..) = delivery_row(&mut connection, &wake_id).await;
    let discarded = answer(
        run(
            &mut connection,
            &mut ids,
            &as_session("creator"),
            operation(json!({"kind": "deliveryDiscard", "operationId": op_id(61), "deliveryId": delivery})),
            at(9),
        )
        .await,
    );

    // Assert: custody proves nothing about the session, so the result is lost; the discard
    // keeps saying the session may have it.
    assert_eq!(
        reconciled,
        (
            DeliveryEvidence::NoEvidence {},
            WakeDeliveryState::Uncertain
        )
    );
    assert_eq!(promoted, "uncertain");
    let WakeAnswer::DeliveryDiscarded {
        possibly_delivered, ..
    } = discarded
    else {
        panic!("expected a discard, got {discarded:?}");
    };
    assert!(possibly_delivered);
}

#[tokio::test]
async fn a_late_hand_over_after_the_promotion_still_settles_a_reconcile_as_accepted() {
    // Arrange: the reconcile made the held delivery uncertain; then the session's hand-over
    // arrives and the mail owner records it.
    let mut ids = Ids(0);
    let (mut connection, wake_id, message, delivery) = held_store(&mut ids).await;
    let _ = reconcile(&mut connection, &mut ids, &delivery, 62, at(8)).await;
    sqlx::query("UPDATE mail_messages SET state='seen', seen_completed_at=? WHERE message_id=?")
        .bind(format_utc_millis(at(9)))
        .bind(message.as_str())
        .execute(&mut connection)
        .await
        .unwrap();
    let seen = WakeMailOutcome::Seen {
        completed_at: at(9),
    };
    let late = settle(&mut connection, &mut ids, &message, seen, at(9)).await;

    // Act
    let reconciled = reconcile(&mut connection, &mut ids, &delivery, 63, at(10)).await;

    // Assert
    assert_eq!(late, WakeMailSettlement::Unchanged);
    assert_eq!(
        reconciled,
        (
            DeliveryEvidence::AcceptedBySession { accepted_at: at(9) },
            WakeDeliveryState::Accepted
        )
    );
    let (_, state, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(state, "accepted");
}

#[tokio::test]
async fn a_held_refusal_after_the_promotion_is_still_written_for_a_reconcile_to_read() {
    // Arrange
    let mut ids = Ids(0);
    let (mut connection, _, message, delivery) = held_store(&mut ids).await;
    let _ = reconcile(&mut connection, &mut ids, &delivery, 64, at(8)).await;

    // Act: the Router refuses the message it holds.
    let in_flight = S4aWakeService::in_transaction(&mut lent(&mut connection))
        .hand_off_in_flight(&message)
        .await
        .unwrap();
    sqlx::query("UPDATE mail_messages SET state='failed', failure_reason='unknownSession' WHERE message_id=?")
        .bind(message.as_str())
        .execute(&mut connection)
        .await
        .unwrap();
    let reconciled = reconcile(&mut connection, &mut ids, &delivery, 65, at(10)).await;

    // Assert: the refusal may still be written, and it settles the delivery as gone.
    assert!(in_flight);
    assert_eq!(
        reconciled,
        (
            DeliveryEvidence::NotDelivered {},
            WakeDeliveryState::NotDelivered
        )
    );
}

/// SQLite's plan for the `EXPLAIN QUERY PLAN` statement `explain`, with two bound texts: one
/// detail line per step.
async fn query_plan(connection: &mut SqliteConnection, explain: &'static str) -> Vec<String> {
    sqlx::query_as::<_, (i64, i64, i64, String)>(explain)
        .bind("019f0000-0000-7000-8000-0000000000a1")
        .bind("019f0000-0000-7000-8000-0000000000a2")
        .fetch_all(connection)
        .await
        .unwrap()
        .into_iter()
        .map(|(.., detail)| detail)
        .collect()
}

#[tokio::test]
async fn finding_a_delivery_by_its_message_seeks_by_key_and_index_and_never_scans() {
    // Arrange: the real migrated Central schema.
    let mut connection = store().await;

    // Act
    let offer = query_plan(
        &mut connection,
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("queries/s4a_read_offer_body.sql")
        ),
    )
    .await;
    let delivery = query_plan(
        &mut connection,
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("queries/s4a_read_delivery_by_message.sql")
        ),
    )
    .await;

    // Assert: the offer is read by its key and the delivery through the wake's index; neither
    // read walks its whole table, so receipts and window ends cost the same at any size.
    assert!(
        offer.iter().all(|step| !step.starts_with("SCAN")),
        "{offer:?}"
    );
    assert!(
        delivery
            .iter()
            .any(|step| step.starts_with("SEARCH automation_wake_deliveries USING INDEX")),
        "{delivery:?}"
    );
    assert!(
        delivery
            .iter()
            .all(|step| !step.starts_with("SCAN automation_wake_deliveries")),
        "{delivery:?}"
    );
}

#[tokio::test]
async fn two_deliveries_handed_off_under_one_message_are_corrupt() {
    // Arrange: the delivery row is duplicated under a second id, same wake and message.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    sqlx::query("INSERT INTO automation_wake_deliveries SELECT '019f0000-0000-7000-8000-00000000ee01', wake_id, occurrence_id, mail_message_id, covered_through_at, state, attempt_count, next_retry_at, state_json, handoff_json, created_at, updated_at FROM automation_wake_deliveries WHERE delivery_id=?")
        .bind(delivery.as_str()).execute(&mut connection).await.unwrap();

    // Act: the Router's hand-over of that message arrives.
    let seen = WakeMailOutcome::Seen {
        completed_at: at(6),
    };
    let result = S4aWakeService::in_transaction(&mut lent(&mut connection))
        .settle_wake_mail(
            &message,
            seen,
            &mut Context {
                now: at(6),
                ids: &mut ids,
            },
        )
        .await;

    // Assert
    assert!(
        matches!(result, Err(StoreFailure::Corrupt { .. })),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_timer_wake_message_finds_no_s4a_delivery() {
    // Arrange: a wake message for a wake with no S4a delivery, as a timer wake writes one.
    let mut ids = Ids(0);
    let (mut connection, _) = fired_store(&mut ids).await;
    let message: MessageId = "019f0000-0000-7000-8000-00000000ee02".parse().unwrap();
    let record = MessageRecord::queued_central(
        message.clone(),
        serde_json::from_value(json!({"machineId": MACHINE, "sessionId": "target"})).unwrap(),
        workspace_model::central_mail::MessageBody::Wake {
            wake_id: "019f0000-0000-7000-8000-00000000ee03".parse().unwrap(),
            text: "timer wake".to_owned().try_into().unwrap(),
            delivery: None,
            generation_guard: None,
        },
        at(5),
    );
    fleet_engine::apply_guarded_statements(&mut lent(&mut connection), offer(&record).unwrap())
        .await
        .unwrap();

    // Act
    let seen = WakeMailOutcome::Seen {
        completed_at: at(6),
    };
    let settled = settle(&mut connection, &mut ids, &message, seen, at(6)).await;

    // Assert
    assert_eq!(settled, WakeMailSettlement::NoDelivery);
}
