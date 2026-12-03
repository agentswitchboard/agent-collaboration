//! What guards a due row's work: a retry only its wake still wants, a folded tick that writes
//! only the wake's own delivery, a due row read early or left behind, and the attempt history
//! a write that keeps its due time must not lose.
use super::due_cases::{interval_until, refuse, wake_with};
use super::*;
use crate::s4a_due_entries::s4a_wake_due_key;
use fleet_engine::{DueOwnerTiming, DueTableChange, apply_due_table_change};

/// The wake's due row at `occurrence`, applied at `now`, with its failure returned.
async fn try_fire(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    wake_id: &WakeId,
    occurrence: EngineTime,
    now: EngineTime,
) -> Result<S4aDueResult, StoreFailure> {
    let mut tx = lent(connection);
    S4aWakeService::in_transaction(&mut tx)
        .fire_due_wake(
            wake_id,
            occurrence,
            ports(connected),
            &mut Context { now, ids },
        )
        .await
}

async fn wake_state(connection: &mut SqliteConnection, wake_id: &WakeId) -> (String, String) {
    sqlx::query_as(
        "SELECT state, COALESCE(finished_reason,'') FROM automation_wakes WHERE wake_id=?",
    )
    .bind(wake_id.as_str())
    .fetch_one(connection)
    .await
    .unwrap()
}

/// The store's wake, its attempt 1 refused, so its one retry is due at 10:10.
async fn retrying_store(ids: &mut Ids) -> (SqliteConnection, WakeId, DeliveryId) {
    let (mut connection, wake_id) = fired_store(ids).await;
    let message = offered(fire(&mut connection, ids, &wake_id, at(5)).await);
    refuse(&mut connection, ids, &message).await;
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    (connection, wake_id, delivery)
}

const NOTHING: S4aDueResult = S4aDueResult::Applied {
    offered: None,
    fired: false,
};

#[tokio::test]
async fn a_retry_whose_wake_is_paused_or_cancelled_before_its_end_is_discarded() {
    // Arrange: two retrying deliveries; one wake is paused and one cancelled, both before
    // their end, without their own steps having touched the delivery.
    let mut ids = Ids(0);
    let (mut paused, paused_wake, paused_delivery) = retrying_store(&mut ids).await;
    sqlx::query("UPDATE automation_wakes SET state='paused' WHERE wake_id=?")
        .bind(paused_wake.as_str())
        .execute(&mut paused)
        .await
        .unwrap();
    let (mut cancelled, cancelled_wake, cancelled_delivery) = retrying_store(&mut ids).await;
    sqlx::query("UPDATE automation_wakes SET state='cancelled', next_due_at=NULL WHERE wake_id=?")
        .bind(cancelled_wake.as_str())
        .execute(&mut cancelled)
        .await
        .unwrap();

    // Act
    let after_pause = handle(&mut paused, &mut ids, &paused_delivery, at(10), connected)
        .await
        .unwrap();
    let after_cancel = handle(
        &mut cancelled,
        &mut ids,
        &cancelled_delivery,
        at(10),
        connected,
    )
    .await
    .unwrap();

    // Assert: neither retry left Central again.
    assert_eq!((after_pause, after_cancel), (NOTHING, NOTHING));
    for (connection, wake_id) in [
        (&mut paused, &paused_wake),
        (&mut cancelled, &cancelled_wake),
    ] {
        let (_, state, attempts, ..) = delivery_row(connection, wake_id).await;
        assert_eq!((state.as_str(), attempts), ("discarded", 0));
        assert_eq!(wake_offers(connection, wake_id).await, 1);
    }
}

#[tokio::test]
async fn a_repeating_wake_completed_before_its_end_discards_a_retry_due_after_it() {
    // Arrange: an interval wake ending at 10:12. Attempt 1 (10:05) is refused, so its retry is
    // due at 10:10; the 10:10 tick folds into it and the wake completes, having no occurrence
    // left before its end.
    let mut ids = Ids(0);
    let (mut connection, _) = fired_store(&mut ids).await;
    let (timing, expiry) = interval_until(12);
    let wake_id = wake_with(&mut connection, &mut ids, 70, timing, expiry, None).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    refuse(&mut connection, &mut ids, &message).await;
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    let _ = fire(&mut connection, &mut ids, &wake_id, at(10)).await;
    assert_eq!(
        wake_state(&mut connection, &wake_id).await,
        ("finished".to_owned(), "completed".to_owned())
    );

    // Act: the retry runs late, at 10:15, past the wake's end.
    let retried = handle_late(
        &mut connection,
        &mut ids,
        &delivery,
        at(10),
        at(15),
        connected,
    )
    .await
    .unwrap();

    // Assert: no second offer.
    assert_eq!(retried, NOTHING);
    let (_, state, attempts, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!((state.as_str(), attempts), ("discarded", 0));
    assert_eq!(wake_offers(&mut connection, &wake_id).await, 1);
}

#[tokio::test]
async fn a_completed_one_shot_retries_its_delivery_even_past_its_end() {
    // Arrange: a one-shot at 10:05 ending at 10:08; attempt 1 is refused, so its retry is due
    // at 10:10, after the end.
    let mut ids = Ids(0);
    let (mut connection, _) = fired_store(&mut ids).await;
    let once = json!({"kind": "at", "at": at(5)});
    let until = json!({"kind": "at", "at": at(8)});
    let wake_id = wake_with(&mut connection, &mut ids, 71, once, until, None).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    refuse(&mut connection, &mut ids, &message).await;
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;

    // Act
    let retried = handle(&mut connection, &mut ids, &delivery, at(10), connected)
        .await
        .unwrap();

    // Assert: the only occurrence's retry still goes out.
    let second = offered(retried);
    let (_, state, attempts, current, _) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!((state.as_str(), attempts), ("dispatching", 2));
    assert_eq!(current, second.as_str());
}

#[tokio::test]
async fn a_damaged_link_naming_another_wakes_delivery_is_corrupt_and_leaves_it_untouched() {
    // Arrange: two wakes, each with a delivery in flight; the first wake's link is damaged to
    // name the second wake's delivery.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    register(&mut connection, "other", 2).await;
    let neighbour = created_wake(
        run(
            &mut connection,
            &mut ids,
            &as_session("creator"),
            send(2, "other", "x"),
            at(0),
        )
        .await,
    );
    let _ = fire(&mut connection, &mut ids, &wake_id, at(5)).await;
    let _ = fire(&mut connection, &mut ids, &neighbour, at(5)).await;
    let (theirs, ..) = delivery_row(&mut connection, &neighbour).await;
    sqlx::query("UPDATE automation_wakes SET delivery_link_json=json_set(delivery_link_json,'$.deliveryId',?) WHERE wake_id=?")
        .bind(theirs.as_str()).bind(wake_id.as_str()).execute(&mut connection).await.unwrap();
    let neighbour_row = "SELECT covered_through_at, updated_at, state_json FROM automation_wake_deliveries WHERE delivery_id=?";
    let before: (String, String, String) = sqlx::query_as(neighbour_row)
        .bind(theirs.as_str())
        .fetch_one(&mut connection)
        .await
        .unwrap();

    // Act: the first wake's 10:10 tick folds into the delivery its link names.
    let result = try_fire(&mut connection, &mut ids, &wake_id, at(10), at(10)).await;

    // Assert
    assert!(
        matches!(result, Err(StoreFailure::Corrupt { .. })),
        "{result:?}"
    );
    let after: (String, String, String) = sqlx::query_as(neighbour_row)
        .bind(theirs.as_str())
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(after, before);
}

#[tokio::test]
async fn a_due_row_read_before_its_occurrence_is_republished_from_its_owner() {
    // Arrange: the wake is due at 10:10 and its retrying delivery too, but each row's
    // effective time was damaged to 10:07, so both are read three minutes early.
    let mut ids = Ids(0);
    let (mut connection, wake_id, delivery) = retrying_store(&mut ids).await;
    for (kind, subject) in [
        ("s4a_wake", wake_id.as_str()),
        ("s4a_wake_delivery", delivery.as_str()),
    ] {
        sqlx::query(
            "UPDATE engine_due_entries SET effective_due_ms=? WHERE work_kind=? AND subject_key=?",
        )
        .bind(ms(at(7)))
        .bind(kind)
        .bind(subject)
        .execute(&mut connection)
        .await
        .unwrap();
    }

    // Act
    let early_wake = try_fire(&mut connection, &mut ids, &wake_id, at(10), at(7))
        .await
        .unwrap();
    let early_delivery = handle_late(
        &mut connection,
        &mut ids,
        &delivery,
        at(10),
        at(7),
        connected,
    )
    .await
    .unwrap();

    // Assert: nothing fired, and each entry is due again when its owner is.
    assert_eq!(
        (early_wake, early_delivery),
        (S4aDueResult::Stale, S4aDueResult::Stale)
    );
    assert_eq!(
        due(&mut connection, "s4a_wake", wake_id.as_str()).await,
        Some(ms(at(10)))
    );
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        Some(ms(at(10)))
    );
    let (_, state, attempts, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!((state.as_str(), attempts), ("retryable", 1));
}

#[tokio::test]
async fn a_due_row_left_behind_for_a_finished_wake_is_removed_even_before_its_time() {
    // Arrange: a one-shot that completed at 10:05, and a stray entry for it at 10:10.
    let mut ids = Ids(0);
    let (mut connection, _) = fired_store(&mut ids).await;
    let once = json!({"kind": "at", "at": at(5)});
    let wake_id = wake_with(
        &mut connection,
        &mut ids,
        72,
        once,
        json!({"kind": "none"}),
        None,
    )
    .await;
    let _ = fire(&mut connection, &mut ids, &wake_id, at(5)).await;
    let stray = DueTableChange::PublishItem(
        DueOwnerTiming::at(s4a_wake_due_key(&wake_id), at(10)).unwrap(),
    );
    apply_due_table_change(&mut lent(&mut connection), &stray, at(6))
        .await
        .unwrap();

    // Act
    let result = try_fire(&mut connection, &mut ids, &wake_id, at(10), at(8))
        .await
        .unwrap();

    // Assert
    assert_eq!(result, S4aDueResult::Stale);
    assert_eq!(
        due(&mut connection, "s4a_wake", wake_id.as_str()).await,
        None
    );
}

#[tokio::test]
async fn a_tick_folded_into_a_delivery_in_flight_keeps_its_attempt_history() {
    // Arrange: attempt 1 is in flight, due at its offer's window end, and that due row has
    // already failed once.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let _ = fire(&mut connection, &mut ids, &wake_id, at(5)).await;
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    let failed_at = format_utc_millis(at(6));
    let next_try =
        format_utc_millis(at(5) + chrono::Duration::hours(24) + chrono::Duration::minutes(5));
    sqlx::query("INSERT INTO engine_work_attempts(attempt_id,machine_kind,subject_key,state,failure_count,next_try_at,last_failure,last_failure_detail,first_failed_at,last_failed_at,retired_at,created_at,updated_at) VALUES ('019f0000-0000-7000-8000-0000000a0001','s4a_wake_delivery',?1,'failing',1,?2,'statementRejected',NULL,?3,?3,NULL,?3,?3)")
        .bind(delivery.as_str()).bind(&next_try).bind(&failed_at).execute(&mut connection).await.unwrap();

    // Act: the 10:10 tick only widens what the delivery covers.
    let covered = fire(&mut connection, &mut ids, &wake_id, at(10)).await;

    // Assert: the delivery's due time did not move, so its history stays.
    assert_eq!(covered, NOTHING);
    let kept: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='s4a_wake_delivery' AND subject_key=?",
    )
    .bind(delivery.as_str())
    .fetch_one(&mut connection)
    .await
    .unwrap();
    assert_eq!(kept, 1);
}
