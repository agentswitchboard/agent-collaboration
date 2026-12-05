//! What Central already knows stops a hand-off before any offer: a disconnected Router is
//! retried once at the next mark and then retired, a session that ended is gone, and a session
//! replaced by a new incarnation fails the guard, on attempt 1 and on its retry alike.
use super::*;

/// A wake guarded to the live incarnation `guard`, due once at `due`.
async fn send_guarded(
    central: &Runtime,
    target: &SessionRef,
    number: u32,
    due: Timestamp,
    guard: &str,
) -> WakeId {
    let answer = command(
        central,
        target,
        json!({
            "kind": "send", "operationId": operation_id(number), "target": target,
            "timing": {"kind": "at", "at": due}, "expiry": {"kind": "none"},
            "text": "check the build", "deliveryMode": "steer", "generationGuard": guard,
            "onExisting": "refuse",
        }),
    )
    .await;
    let WakeAnswer::Created { wake_id, .. } = answer else {
        panic!("expected a created wake, got {answer:?}");
    };
    wake_id
}

#[tokio::test]
async fn a_disconnected_router_is_retried_once_at_the_next_mark_then_retired_with_no_offer() {
    // Arrange: the target's Router holds no link to Central.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let due = due_mark(fixture.clock.utc_now());
    let wake_id = send_once(&central, &target, 50, due).await;

    // Act
    fixture.set_utc(due).await;
    let fired = central.after_event().await.unwrap();
    let first = delivery_state(&central, &wake_id).await;
    fixture.set_utc(minutes(due, 5)).await;
    central.after_event().await.unwrap();

    // Assert: attempt 1 fired and waited for the next mark; attempt 2 retired; no offer ever.
    assert_eq!(fired.work.wakes_fired, 1);
    assert_eq!(
        (&first["state"], &first["attempt"]),
        (&json!("retryable"), &json!(1))
    );
    assert_eq!(
        first["nextRetryAt"]
            .as_str()
            .unwrap()
            .parse::<Timestamp>()
            .unwrap(),
        minutes(due, 5)
    );
    assert_eq!(
        delivery_state(&central, &wake_id).await,
        json!({"state": "retired", "attempt": 2, "reason": "machineNotConnected"})
    );
    assert_eq!(offers(&central, &wake_id).await, 0);
    let (delivery_id, ..) = delivery(&central, &wake_id).await;
    assert!(delivery_due(&central, &delivery_id).await.is_empty());
    fixture.host.close().await;
}

#[tokio::test]
async fn an_ended_session_or_a_replaced_incarnation_fails_the_hand_off_before_any_offer() {
    // Arrange: a wake whose session ends before it fires, and a guarded wake whose first
    // attempt finds the Router disconnected and whose session is then replaced.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    register_live(&central, &target, 1).await;
    let ending = SessionRef {
        machine_id: target.machine_id.clone(),
        session_id: "ending".parse().unwrap(),
    };
    let guarded = SessionRef {
        machine_id: target.machine_id.clone(),
        session_id: "guarded".parse().unwrap(),
    };
    register_live(&central, &ending, 2).await;
    register_live(&central, &guarded, 3).await;
    let due = due_mark(fixture.clock.utc_now());
    let gone = send_once(&central, &ending, 51, due).await;
    let live = "019bc1c0-0000-7000-8000-000000000003";
    let replaced = send_guarded(&central, &guarded, 52, due, live).await;
    raw(
        &central,
        "UPDATE actor_machine_sessions SET session_state='ended' WHERE current_agent_session_id='ending'",
        vec![],
    )
    .await;
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();
    let waiting = delivery_state(&central, &replaced).await;
    let newer = "019bc1c0-0000-7000-8000-0000000000ff";
    raw(&central, "INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) VALUES (?,'session','2030-01-01T00:00:00.000Z','2030-01-01T00:00:00.000Z')", vec![text(newer)]).await;
    raw(
        &central,
        "UPDATE actor_machine_sessions SET central_session_id=? WHERE current_agent_session_id='guarded'",
        vec![text(newer)],
    )
    .await;
    let _link = connect(&fixture).await;

    // Act: the guarded wake's retry runs with the Router back.
    fixture.set_utc(minutes(due, 5)).await;
    central.after_event().await.unwrap();

    // Assert
    assert_eq!(
        delivery_state(&central, &gone).await,
        json!({"state": "failed", "reason": "sessionGone"})
    );
    assert_eq!(waiting["state"], "retryable");
    assert_eq!(
        delivery_state(&central, &replaced).await,
        json!({"state": "failed", "reason": "generationMismatch"})
    );
    assert_eq!(offers(&central, &gone).await, 0);
    assert_eq!(offers(&central, &replaced).await, 0);
    fixture.host.close().await;
}

#[tokio::test]
async fn a_guarded_offer_carries_its_mode_and_guard_to_the_router() {
    // Arrange
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let target = session(&fixture.caller);
    let guarded = SessionRef {
        machine_id: target.machine_id.clone(),
        session_id: "guarded".parse().unwrap(),
    };
    register_live(&central, &guarded, 4).await;
    let _link = connect(&fixture).await;
    let due = due_mark(fixture.clock.utc_now());
    let live = "019bc1c0-0000-7000-8000-000000000004";
    let wake_id = send_guarded(&central, &guarded, 53, due, live).await;

    // Act
    fixture.set_utc(due).await;
    central.after_event().await.unwrap();

    // Assert
    let (_, _, _, message) = delivery(&central, &wake_id).await;
    let body = rows(
        &central,
        "SELECT json_extract(body,'$.delivery'),json_extract(body,'$.generationGuard') FROM mail_messages WHERE message_id=?",
        vec![text(&message)],
    )
    .await;
    assert_eq!(body, [vec![text("steer"), text(live)]]);
    fixture.host.close().await;
}
