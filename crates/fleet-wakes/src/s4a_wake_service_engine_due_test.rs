//! What stops a hand-off before its offer, a delivery's due row at its offer's window end, a
//! retry its wake no longer wants, and due rows that no longer match their owner.
use super::*;

/// A wake for "target" with this timing and expiry, sent by "creator" at 10:00.
async fn wake_with(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    number: u16,
    timing: serde_json::Value,
    expiry: serde_json::Value,
    guard: Option<&str>,
) -> WakeId {
    let mut send = json!({
        "kind": "send", "operationId": op_id(number), "target": target("target"),
        "timing": timing, "expiry": expiry, "text": "check the build",
        "deliveryMode": "steer", "onExisting": "replace",
    });
    if let Some(guard) = guard {
        send["generationGuard"] = json!(guard);
    }
    created_wake(
        run(
            connection,
            ids,
            &as_session("creator"),
            operation(send),
            at(0),
        )
        .await,
    )
}

fn interval_until(end: i64) -> (serde_json::Value, serde_json::Value) {
    (
        json!({"kind": "interval", "seconds": 300}),
        json!({"kind": "at", "at": at(end)}),
    )
}

async fn refuse(connection: &mut SqliteConnection, ids: &mut Ids, message: &MessageId) {
    let refusal = WakeMailOutcome::Refused(MessageRefusal::CannotSteer);
    assert_eq!(
        settle(connection, ids, message, refusal, at(6)).await,
        WakeMailSettlement::Advanced
    );
}

async fn state_json(connection: &mut SqliteConnection, wake_id: &WakeId) -> serde_json::Value {
    let stored: String =
        sqlx::query_scalar("SELECT state_json FROM automation_wake_deliveries WHERE wake_id=?")
            .bind(wake_id.as_str())
            .fetch_one(connection)
            .await
            .unwrap();
    serde_json::from_str(&stored).unwrap()
}

#[tokio::test]
async fn a_gone_session_or_a_replaced_incarnation_fails_the_hand_off_with_no_offer() {
    // Arrange: one wake guarded to the live incarnation, then that session is replaced; a
    // second store's target session ends instead.
    let mut ids = Ids(0);
    let (mut replaced, _) = fired_store(&mut ids).await;
    let live = "019bc1c0-0000-7000-8000-000000000001";
    let (timing, expiry) = interval_until(60);
    let guarded = wake_with(
        &mut replaced,
        &mut ids,
        50,
        timing.clone(),
        expiry.clone(),
        Some(live),
    )
    .await;
    sqlx::query("UPDATE actor_machine_sessions SET central_session_id='019bc1c0-0000-7000-8000-0000000000ff' WHERE agent_session_id='target'")
        .execute(&mut replaced).await.unwrap();
    let (mut ended, gone) = fired_store(&mut ids).await;
    sqlx::query(
        "UPDATE actor_machine_sessions SET session_state='ended' WHERE agent_session_id='target'",
    )
    .execute(&mut ended)
    .await
    .unwrap();

    // Act
    let mismatch = fire(&mut replaced, &mut ids, &guarded, at(5)).await;
    let missing = fire(&mut ended, &mut ids, &gone, at(5)).await;

    // Assert: each attempt fired and failed permanently on Central's own knowledge.
    for result in [mismatch, missing] {
        assert_eq!(
            result,
            S4aDueResult::Applied {
                offered: None,
                fired: true
            }
        );
    }
    assert_eq!(
        state_json(&mut replaced, &guarded).await,
        json!({"state": "failed", "reason": "generationMismatch"})
    );
    assert_eq!(
        state_json(&mut ended, &gone).await,
        json!({"state": "failed", "reason": "sessionGone"})
    );
    assert_eq!(wake_offers(&mut replaced, &guarded).await, 0);
    assert_eq!(wake_offers(&mut ended, &gone).await, 0);
}

#[tokio::test]
async fn a_guarded_offer_carries_its_guard_and_a_retry_checks_it_again() {
    // Arrange: a guarded wake whose first attempt finds the Router disconnected.
    let mut ids = Ids(0);
    let (mut connection, _) = fired_store(&mut ids).await;
    let live = "019bc1c0-0000-7000-8000-000000000001";
    let (timing, expiry) = interval_until(60);
    let wake_id = wake_with(&mut connection, &mut ids, 51, timing, expiry, Some(live)).await;
    let _ = fire_with(&mut connection, &mut ids, &wake_id, at(5), disconnected).await;
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    sqlx::query("UPDATE actor_machine_sessions SET central_session_id='019bc1c0-0000-7000-8000-0000000000ff' WHERE agent_session_id='target'")
        .execute(&mut connection).await.unwrap();

    // Act
    let retried = handle(&mut connection, &mut ids, &delivery, at(10), connected)
        .await
        .unwrap();

    // Assert: the retry met a replaced incarnation and failed without an offer.
    assert_eq!(
        retried,
        S4aDueResult::Applied {
            offered: None,
            fired: false
        }
    );
    assert_eq!(
        state_json(&mut connection, &wake_id).await,
        json!({"state": "failed", "reason": "generationMismatch"})
    );
    assert_eq!(wake_offers(&mut connection, &wake_id).await, 0);

    // And with the incarnation back, a fresh guarded wake's offer names the guard and mode.
    sqlx::query(
        "UPDATE actor_machine_sessions SET central_session_id=? WHERE agent_session_id='target'",
    )
    .bind(live)
    .execute(&mut connection)
    .await
    .unwrap();
    let (timing, expiry) = interval_until(60);
    let fresh = wake_with(&mut connection, &mut ids, 52, timing, expiry, Some(live)).await;
    let message = offered(fire(&mut connection, &mut ids, &fresh, at(5)).await);
    let body: String = sqlx::query_scalar("SELECT body FROM mail_messages WHERE message_id=?")
        .bind(message.as_str())
        .fetch_one(&mut connection)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        (&body["delivery"], &body["generationGuard"]),
        (&json!("steer"), &json!(live))
    );
}

#[tokio::test]
async fn a_disconnected_router_is_retried_once_at_the_next_mark_then_retired_with_no_offer() {
    // Arrange
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;

    // Act: attempt 1 and its retry both find the Router disconnected.
    let first = fire_with(&mut connection, &mut ids, &wake_id, at(5), disconnected).await;
    let (delivery, state, attempts, _, retry_at) = delivery_row(&mut connection, &wake_id).await;
    let due_retry = due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await;
    let second = handle(&mut connection, &mut ids, &delivery, at(10), disconnected)
        .await
        .unwrap();

    // Assert
    assert_eq!(
        first,
        S4aDueResult::Applied {
            offered: None,
            fired: true
        }
    );
    assert_eq!(
        (state.as_str(), attempts, retry_at.as_deref()),
        ("retryable", 1, Some("2026-12-02T10:10:00.000Z"))
    );
    assert_eq!(due_retry, Some(ms(at(10))));
    assert_eq!(
        second,
        S4aDueResult::Applied {
            offered: None,
            fired: false
        }
    );
    assert_eq!(
        state_json(&mut connection, &wake_id).await,
        json!({"state": "retired", "attempt": 2, "reason": "machineNotConnected"})
    );
    assert_eq!(wake_offers(&mut connection, &wake_id).await, 0);
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        None
    );
}

#[tokio::test]
async fn at_its_offer_window_end_a_delivery_waits_for_the_expiry_then_becomes_uncertain() {
    // Arrange: the offer's window ends at 10:05 the next day.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    let window = at(5) + chrono::Duration::hours(24);

    // Act: the window ends before Central's expiry ran; then the expiry runs, but the step
    // after it does not (a crash between the two commits).
    let waiting = handle(&mut connection, &mut ids, &delivery, window, connected)
        .await
        .unwrap();
    let (_, still, ..) = delivery_row(&mut connection, &wake_id).await;
    expire_offer(&mut connection, message.as_str()).await;
    let due_after_expiry = due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await;
    let recovered = handle(&mut connection, &mut ids, &delivery, window, connected)
        .await
        .unwrap();

    // Assert: the delivery waited, kept its due row through the gap, and its own due row
    // settled it uncertain without any reconcile.
    assert_eq!(waiting, S4aDueResult::OfferAwaitingExpiry);
    assert_eq!(still, "dispatching");
    assert_eq!(due_after_expiry, Some(ms(window)));
    assert_eq!(
        recovered,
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
async fn a_retry_due_after_its_wake_ended_finishes_the_wake_and_discards_the_retry() {
    // Arrange: a repeating wake ending at 10:15 whose attempt 1 is refused at 10:06, so its
    // retry is due at 10:10. The wake's own 10:10 row has not run (it is backing off), so the
    // wake is still active, past its end, when the retry runs late at 10:15.
    let mut ids = Ids(0);
    let (mut connection, _) = fired_store(&mut ids).await;
    let (timing, expiry) = interval_until(15);
    let wake_id = wake_with(&mut connection, &mut ids, 53, timing, expiry, None).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    refuse(&mut connection, &mut ids, &message).await;
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!(next_due(&mut connection, &wake_id).await, at(10));

    // Act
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

    // Assert: no second attempt; the wake finished on its time limit with nothing due.
    assert_eq!(
        retried,
        S4aDueResult::Applied {
            offered: None,
            fired: false
        }
    );
    let (_, state, attempts, ..) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!((state.as_str(), attempts), ("discarded", 0));
    let (wake_state, reason): (String, Option<String>) =
        sqlx::query_as("SELECT state,finished_reason FROM automation_wakes WHERE wake_id=?")
            .bind(wake_id.as_str())
            .fetch_one(&mut connection)
            .await
            .unwrap();
    assert_eq!(
        (wake_state.as_str(), reason.as_deref()),
        ("finished", Some("timeLimit"))
    );
    assert_eq!(wake_offers(&mut connection, &wake_id).await, 1);
    assert_eq!(
        due(&mut connection, "s4a_wake", wake_id.as_str()).await,
        None
    );
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        None
    );
}

#[tokio::test]
async fn a_completed_one_shot_wake_still_retries_its_delivery() {
    // Arrange: a one-shot wake at 10:05 that completes as it fires; attempt 1 is refused.
    let mut ids = Ids(0);
    let (mut connection, _) = fired_store(&mut ids).await;
    let once = json!({"kind": "at", "at": at(5)});
    let wake_id = wake_with(
        &mut connection,
        &mut ids,
        54,
        once,
        json!({"kind": "none"}),
        None,
    )
    .await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    refuse(&mut connection, &mut ids, &message).await;
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;

    // Act
    let retried = handle(&mut connection, &mut ids, &delivery, at(10), connected)
        .await
        .unwrap();

    // Assert
    let second = offered(retried);
    let (_, state, attempts, current, _) = delivery_row(&mut connection, &wake_id).await;
    assert_eq!((state.as_str(), attempts), ("dispatching", 2));
    assert_eq!(current, second.as_str());
    assert_eq!(wake_offers(&mut connection, &wake_id).await, 2);
}

#[tokio::test]
async fn a_retry_whose_saved_hand_off_disagrees_with_its_wake_is_damaged() {
    // Arrange: the saved hand-off's text no longer matches the wake's message.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    refuse(&mut connection, &mut ids, &message).await;
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    sqlx::query("UPDATE automation_wake_deliveries SET handoff_json=json_set(handoff_json,'$.text','tampered') WHERE delivery_id=?")
        .bind(delivery.as_str()).execute(&mut connection).await.unwrap();

    // Act
    let result = handle(&mut connection, &mut ids, &delivery, at(10), connected).await;

    // Assert
    assert!(
        matches!(result, Err(StoreFailure::Corrupt { .. })),
        "{result:?}"
    );
    assert_eq!(wake_offers(&mut connection, &wake_id).await, 1);
}

#[tokio::test]
async fn due_rows_that_no_longer_match_their_owner_are_repaired_or_removed() {
    // Arrange: a wake whose due row names the wrong time, a wake row that is gone, and a
    // delivery row that is gone.
    let mut ids = Ids(0);
    let (mut connection, wake_id) = fired_store(&mut ids).await;
    let message = offered(fire(&mut connection, &mut ids, &wake_id, at(5)).await);
    refuse(&mut connection, &mut ids, &message).await;
    let (delivery, ..) = delivery_row(&mut connection, &wake_id).await;
    register(&mut connection, "other", 2).await;
    let lost = created_wake(
        run(
            &mut connection,
            &mut ids,
            &as_session("creator"),
            send(2, "other", "x"),
            at(0),
        )
        .await,
    );
    sqlx::query("DELETE FROM automation_wakes WHERE wake_id=?")
        .bind(lost.as_str())
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query("UPDATE engine_due_entries SET occurrence_ms=?1, base_due_ms=?1, effective_due_ms=?1 WHERE work_kind='s4a_wake' AND subject_key=?2")
        .bind(ms(at(7))).bind(wake_id.as_str()).execute(&mut connection).await.unwrap();

    // Act
    let wrong_time = fire(&mut connection, &mut ids, &wake_id, at(7)).await;
    let no_wake = fire(&mut connection, &mut ids, &lost, at(5)).await;
    sqlx::query("DELETE FROM automation_wake_deliveries WHERE delivery_id=?")
        .bind(delivery.as_str())
        .execute(&mut connection)
        .await
        .unwrap();
    let no_delivery = handle(&mut connection, &mut ids, &delivery, at(10), connected)
        .await
        .unwrap();

    // Assert: each stale row did nothing but leave the table matching its owner.
    assert_eq!(
        (wrong_time, no_wake, no_delivery),
        (
            S4aDueResult::Stale,
            S4aDueResult::Stale,
            S4aDueResult::Stale
        )
    );
    assert_eq!(
        due(&mut connection, "s4a_wake", wake_id.as_str()).await,
        Some(ms(at(10)))
    );
    assert_eq!(due(&mut connection, "s4a_wake", lost.as_str()).await, None);
    assert_eq!(
        due(&mut connection, "s4a_wake_delivery", delivery.as_str()).await,
        None
    );
}

#[tokio::test]
async fn a_paused_wake_reaching_its_end_finishes_on_its_time_limit_without_firing() {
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
    assert_eq!(
        ended,
        S4aDueResult::Applied {
            offered: None,
            fired: false
        }
    );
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
