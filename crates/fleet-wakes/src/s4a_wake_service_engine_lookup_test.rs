//! Finding the delivery a wake mail message was handed off under: one indexed seek on the
//! message, never a scan; a message no S4a delivery claims is never read, whatever its body
//! holds; and a claimed message whose offer disagrees with its delivery is that delivery's
//! damage.
use super::*;

/// SQLite's plan for the `EXPLAIN QUERY PLAN` statement `explain`, with one bound text: one
/// detail line per step.
async fn query_plan(connection: &mut SqliteConnection, explain: &'static str) -> Vec<String> {
    sqlx::query_as::<_, (i64, i64, i64, String)>(explain)
        .bind("019f0000-0000-7000-8000-0000000000a1")
        .fetch_all(connection)
        .await
        .unwrap()
        .into_iter()
        .map(|(.., detail)| detail)
        .collect()
}

async fn settle_result(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    message: &MessageId,
    outcome: WakeMailOutcome,
) -> Result<WakeMailSettlement, StoreFailure> {
    S4aWakeService::in_transaction(&mut lent(connection))
        .settle_wake_mail(message, outcome, &mut Context { now: at(6), ids })
        .await
}

/// A wake message for a wake with no S4a delivery, as a timer wake writes one.
async fn timer_wake_message(connection: &mut SqliteConnection, number: u32) -> MessageId {
    let message: MessageId = format!("019f0000-0000-7000-8000-0000000{number:05x}")
        .parse()
        .unwrap();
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
    fleet_engine::apply_guarded_statements(
        &mut lent(connection),
        offer(&record, None).unwrap().into_batch().statements,
    )
    .await
    .unwrap();
    message
}

#[tokio::test]
async fn finding_a_delivery_by_its_message_seeks_its_unique_index_and_never_scans() {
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

    // Assert: the delivery is sought through its message's own index and the offer by its
    // key; neither read walks its whole table, so receipts and window ends cost the same at
    // any size.
    assert!(
        delivery.iter().any(|step| step.starts_with(
            "SEARCH automation_wake_deliveries USING INDEX wake_deliveries_by_mail_message"
        )),
        "{delivery:?}"
    );
    assert!(
        delivery.iter().all(|step| !step.starts_with("SCAN")),
        "{delivery:?}"
    );
    assert!(
        offer.iter().all(|step| !step.starts_with("SCAN")),
        "{offer:?}"
    );
}

#[tokio::test]
async fn a_second_delivery_under_another_wake_cannot_claim_the_same_message() {
    // Arrange: a delivery in flight under its wake mail message.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let _ = fire(&mut connection, &mut ids, &wake_id, at(5)).await;
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;

    // Act: another wake's delivery is written claiming the same message.
    let claimed = sqlx::query("INSERT INTO automation_wake_deliveries SELECT '019f0000-0000-7000-8000-00000000ee01', '019f0000-0000-7000-8000-00000000ee04', occurrence_id, mail_message_id, covered_through_at, state, attempt_count, next_retry_at, state_json, handoff_json, created_at, updated_at FROM automation_wake_deliveries WHERE delivery_id=?")
        .bind(delivery.as_str())
        .execute(&mut connection)
        .await;

    // Assert: the message's unique index refuses it, whatever wake it names.
    let Err(sqlx::Error::Database(refusal)) = claimed else {
        panic!("a second claim on one message must be refused, got {claimed:?}");
    };
    assert!(refusal.is_unique_violation(), "{refusal:?}");
}

#[tokio::test]
async fn a_claimed_message_whose_offer_names_another_wake_is_corrupt_on_a_receipt() {
    // Arrange: the delivery's offer is damaged to name another wake.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    sqlx::query("UPDATE mail_messages SET body=json_set(body,'$.wakeId','019f0000-0000-7000-8000-0000000000ee') WHERE message_id=?")
        .bind(message.as_str()).execute(&mut connection).await.unwrap();

    // Act: the Router takes the message into its inbox.
    let result = settle_result(
        &mut connection,
        &mut ids,
        &message,
        WakeMailOutcome::Delivered,
    )
    .await;

    // Assert: the receipt fails with the damage, so the mail cannot settle alone.
    assert!(
        matches!(result, Err(StoreFailure::Corrupt { .. })),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_timer_wake_message_finds_no_s4a_delivery_even_with_an_unreadable_body() {
    // Arrange: two timer wake messages, one readable and one whose body is not JSON.
    let mut ids = Ids(0);
    let (mut connection, _) = fired_store(&mut ids).await;
    let readable = timer_wake_message(&mut connection, 0xee02).await;
    let unreadable = timer_wake_message(&mut connection, 0xee05).await;
    sqlx::query("UPDATE mail_messages SET body='{not json' WHERE message_id=?")
        .bind(unreadable.as_str())
        .execute(&mut connection)
        .await
        .unwrap();
    let seen = WakeMailOutcome::Seen {
        completed_at: at(6),
    };

    // Act
    let from_readable = settle_result(&mut connection, &mut ids, &readable, seen).await;
    let from_unreadable = settle_result(&mut connection, &mut ids, &unreadable, seen).await;

    // Assert: no S4a delivery claims either, so neither body is read.
    assert_eq!(from_readable.unwrap(), WakeMailSettlement::NoDelivery);
    assert_eq!(from_unreadable.unwrap(), WakeMailSettlement::NoDelivery);
}
