//! Lifecycle replies that agree with the stored wake, a damaged delivery link that changes
//! nothing, and the legacy timer cancel that never reaches an S4a wake, against the real
//! migrated Central SQLite schema.
use super::delivery_cases::seed_delivery;
use super::*;
use crate::s4a_delivery_machine::DeliveryState;
use crate::s4a_wake_model::{DeliveryView, WakeDeliveryLink, WakeFirstFire};
use central_storage::{ReadOutcome, SqlValue, Statement};
use workspace_model::automation_timing::{ExpiryRule, FinishReason, TimingRule};
use workspace_model::central_mail as mail;
use workspace_model::s4a_wake_wire::{WakeLifecycleCommand, WakeOperationStatus};

/// A one-shot due five minutes after it is sent, ending by default a day after that.
fn one_shot(id: u16, to: &str, text: &str) -> WakeOperation {
    let mut operation = send(id, to, text);
    if let WakeOperation::Send { timing, expiry, .. } = &mut operation {
        *timing = TimingRule::After { seconds: 300 };
        *expiry = ExpiryRule::None;
    }
    operation
}

fn lifecycle(kind: &str, id: u16, wake_id: &WakeId) -> WakeOperation {
    operation(json!({"kind": kind, "operationId": op_id(id), "wakeId": wake_id}))
}

/// The wake's state and latest change, as `show` reports them.
async fn shown(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    wake_id: &WakeId,
) -> (WakeState, workspace_ids::ChangeId) {
    let WakeAnswer::Shown { wake, .. } = answer(
        run(
            connection,
            ids,
            &owner(),
            operation(json!({"kind": "show", "wakeId": wake_id})),
            at(90),
        )
        .await,
    ) else {
        panic!("expected shown");
    };
    (wake.state, wake.latest_change_id)
}

async fn shown_state(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    wake_id: &WakeId,
) -> WakeState {
    shown(connection, ids, wake_id).await.0
}

/// A `finished` answer: what was asked, why Central finished the wake, and the change it
/// recorded.
fn finished(
    reply: &WakeCommandReply,
) -> (WakeLifecycleCommand, FinishReason, workspace_ids::ChangeId) {
    let WakeResult::Answered(WakeAnswer::Finished {
        requested,
        reason,
        latest_change_id,
        ..
    }) = &reply.result
    else {
        panic!("expected finished, got {reply:?}");
    };
    (*requested, *reason, latest_change_id.clone())
}

/// The same request again, later: it must return the very answer Central recorded, and
/// an operation lookup must report it applied.
async fn assert_replayed(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    request: WakeOperation,
    first: &WakeCommandReply,
) {
    let caller = as_session("creator");
    let operation_id = request.operation_id().unwrap().clone();
    let repeat = run(connection, ids, &caller, request, at(95)).await;
    assert_eq!(&repeat, first, "a repeat returns the recorded answer");
    let lookup = json!({"kind": "operationShow", "operationId": operation_id});
    let WakeAnswer::OperationShown { status, .. } =
        answer(run(connection, ids, &caller, operation(lookup), at(95)).await)
    else {
        panic!("expected an operation");
    };
    let WakeResult::Answered(recorded) = &first.result else {
        panic!("expected an answer");
    };
    assert_eq!(
        status,
        WakeOperationStatus::Applied {
            answer: Box::new(recorded.clone())
        }
    );
}

#[tokio::test]
async fn a_pause_or_resume_at_the_end_finishes_the_wake_on_its_time_limit_and_says_so() {
    // Arrange: two wakes ending at 11:00, the second paused.
    let mut connection = store().await;
    register(&mut connection, "target", 1).await;
    register(&mut connection, "other", 2).await;
    register(&mut connection, "third", 3).await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    let cancelled = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            send(7, "third", "c"),
            at(0),
        )
        .await,
    );
    let active = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            send(1, "target", "a"),
            at(0),
        )
        .await,
    );
    let paused = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            send(2, "other", "b"),
            at(0),
        )
        .await,
    );
    answer(
        run(
            &mut connection,
            &mut ids,
            &creator,
            lifecycle("pause", 3, &paused),
            at(1),
        )
        .await,
    );
    let time_limit = WakeState::Finished {
        reason: FinishReason::TimeLimit,
    };

    // Act
    let pause = run(
        &mut connection,
        &mut ids,
        &creator,
        lifecycle("pause", 4, &active),
        at(60),
    )
    .await;
    let resume = run(
        &mut connection,
        &mut ids,
        &creator,
        lifecycle("resume", 5, &paused),
        at(61),
    )
    .await;
    let cancel = run(
        &mut connection,
        &mut ids,
        &creator,
        lifecycle("cancel", 8, &cancelled),
        at(60),
    )
    .await;

    // Assert: each answer says what Central did and names the change it recorded, a repeat
    // gets that same answer back, and the slot is free again.
    let cases = [
        (
            &pause,
            &active,
            WakeLifecycleCommand::Pause,
            lifecycle("pause", 4, &active),
        ),
        (
            &resume,
            &paused,
            WakeLifecycleCommand::Resume,
            lifecycle("resume", 5, &paused),
        ),
        (
            &cancel,
            &cancelled,
            WakeLifecycleCommand::Cancel,
            lifecycle("cancel", 8, &cancelled),
        ),
    ];
    for (reply, wake_id, requested, request) in cases {
        let (asked, reason, change) = finished(reply);
        assert_eq!((asked, reason), (requested, FinishReason::TimeLimit));
        assert_eq!(
            shown(&mut connection, &mut ids, wake_id).await,
            (time_limit, change)
        );
        assert_replayed(&mut connection, &mut ids, request, reply).await;
    }
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_events WHERE event_kind='time_limit'"
        )
        .await,
        3
    );
    assert!(matches!(
        answer(
            run(
                &mut connection,
                &mut ids,
                &creator,
                one_shot(6, "target", "again"),
                at(61)
            )
            .await
        ),
        WakeAnswer::Created { .. }
    ));
}

#[tokio::test]
async fn resuming_a_paused_one_shot_whose_only_occurrence_went_by_finishes_it_and_says_so() {
    // Arrange: a one-shot due at 10:05, paused before it fired.
    let mut connection = store().await;
    register(&mut connection, "target", 1).await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    let wake_id = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            one_shot(1, "target", "once"),
            at(0),
        )
        .await,
    );
    answer(
        run(
            &mut connection,
            &mut ids,
            &creator,
            lifecycle("pause", 2, &wake_id),
            at(1),
        )
        .await,
    );

    // Act
    let resume = run(
        &mut connection,
        &mut ids,
        &creator,
        lifecycle("resume", 3, &wake_id),
        at(10),
    )
    .await;

    // Assert: never `resumed` beside a finished wake, and never a refusal that says nothing
    // changed: the answer is the recorded finish, and a repeat returns it.
    let completed = WakeState::Finished {
        reason: FinishReason::Completed,
    };
    let (asked, reason, change) = finished(&resume);
    assert_eq!(
        (asked, reason),
        (WakeLifecycleCommand::Resume, FinishReason::Completed)
    );
    assert_eq!(
        shown(&mut connection, &mut ids, &wake_id).await,
        (completed, change)
    );
    assert_replayed(
        &mut connection,
        &mut ids,
        lifecycle("resume", 3, &wake_id),
        &resume,
    )
    .await;
    assert_eq!(
        count(&mut connection, "SELECT COUNT(*) FROM automation_wakes WHERE wake_kind='s4a' AND state IN ('active','paused')").await,
        0
    );
}

#[tokio::test]
async fn a_damaged_link_to_another_wakes_delivery_is_refused_and_changes_nothing() {
    // Arrange: wake B has an uncertain delivery; wake A's link is damaged to point at it.
    let mut connection = store().await;
    register(&mut connection, "target", 1).await;
    register(&mut connection, "other", 2).await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    let wake_a = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            send(1, "target", "a"),
            at(0),
        )
        .await,
    );
    let wake_b = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            send(2, "other", "b"),
            at(0),
        )
        .await,
    );
    let uncertain = DeliveryState::Uncertain {
        attempt: 1,
        discard_on_failure: false,
    };
    let b_delivery = seed_delivery(&mut connection, &wake_b, 1, uncertain, true).await;
    {
        let mut tx = lent(&mut connection);
        let mut repository = WakeRepository { tx: &mut tx };
        let prior = repository.wake(&wake_a).await.unwrap().unwrap();
        let mut damaged = prior.clone();
        let occurrence: workspace_model::automation_timing::OccurrenceId =
            "019f0000-0000-7000-8000-0000000c0001"
                .to_owned()
                .try_into()
                .unwrap();
        damaged.wake.first_fire = Some(WakeFirstFire {
            occurrence_id: occurrence.clone(),
            due_at: at(5),
            fired_at: at(5),
        });
        damaged.wake.delivery = Some(WakeDeliveryLink {
            delivery_id: b_delivery.clone(),
            occurrence_id: occurrence,
            covered_through_at: at(5),
            view: DeliveryView::Uncertain,
        });
        damaged.latest_change_id = op_id(90).parse().unwrap();
        repository.update_wake(&prior, &damaged).await.unwrap();
    }
    let rows = |sql| sqlx::query_as::<_, (String, String)>(sql);
    let b_before =
        rows("SELECT state_json, updated_at FROM automation_wake_deliveries WHERE delivery_id=?")
            .bind(b_delivery.as_str())
            .fetch_one(&mut connection)
            .await
            .unwrap();
    let a_before = rows("SELECT state, latest_change_id FROM automation_wakes WHERE wake_id=?")
        .bind(wake_a.as_str())
        .fetch_one(&mut connection)
        .await
        .unwrap();

    // Act
    let mut tx = lent(&mut connection);
    let cancelled = S4aWakeService::in_transaction(&mut tx)
        .execute_fixture(
            &creator,
            lifecycle("cancel", 3, &wake_a),
            &mut Context {
                now: at(6),
                ids: &mut ids,
            },
        )
        .await;

    // Assert
    assert!(
        matches!(cancelled, Err(StoreFailure::Corrupt { .. })),
        "{cancelled:?}"
    );
    let b_after =
        rows("SELECT state_json, updated_at FROM automation_wake_deliveries WHERE delivery_id=?")
            .bind(b_delivery.as_str())
            .fetch_one(&mut connection)
            .await
            .unwrap();
    let a_after = rows("SELECT state, latest_change_id FROM automation_wakes WHERE wake_id=?")
        .bind(wake_a.as_str())
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!((b_after, a_after), (b_before, a_before));
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_operation_receipts WHERE operation_kind='cancel'"
        )
        .await,
        0
    );
}

/// Runs a legacy statement with its text arguments; returns the rows it read or changed.
async fn legacy_rows(connection: &mut SqliteConnection, statement: &Statement) -> u64 {
    let mut query = sqlx::query(statement.sql);
    for arg in &statement.args {
        let SqlValue::Text(text) = arg else {
            panic!("legacy statements bind text only: {arg:?}");
        };
        query = query.bind(text.clone());
    }
    if statement.sql.starts_with("SELECT") {
        u64::try_from(query.fetch_all(&mut *connection).await.unwrap().len()).unwrap()
    } else {
        query
            .execute(&mut *connection)
            .await
            .unwrap()
            .rows_affected()
    }
}

#[tokio::test]
async fn the_legacy_timer_cancel_and_timer_transitions_never_reach_an_s4a_wake() {
    // Arrange: an active S4a wake holding its target's slot.
    let mut connection = store().await;
    register(&mut connection, "target", 1).await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    let wake_id = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            send(1, "target", "a"),
            at(0),
        )
        .await,
    );
    let stored = |sql| sqlx::query_as::<_, (String, String, String)>(sql);
    let row_sql =
        "SELECT state, updated_at, latest_change_id FROM automation_wakes WHERE wake_id=?";
    let before = stored(row_sql)
        .bind(wake_id.as_str())
        .fetch_one(&mut connection)
        .await
        .unwrap();
    // The timer lane's guard columns exactly as stored: only the kind fence can refuse them.
    let (target, due_at, text, state, created_at, updated_at) =
        sqlx::query_as::<_, (String, String, String, String, String, String)>(
            "SELECT target, due_at, text, state, created_at, updated_at FROM automation_wakes WHERE wake_id=?",
        )
        .bind(wake_id.as_str()).fetch_one(&mut connection).await.unwrap();

    // Act: the legacy cancel reads, then plans as if it had found an active timer wake.
    let read = crate::cancel_wake_read(&wake_id);
    let found = legacy_rows(&mut connection, &read).await;
    let empty = ReadOutcome {
        columns: vec!["state".into()],
        rows: vec![],
    };
    let not_found = crate::plan_cancel_wake(&wake_id, at(1), &empty).unwrap();
    let forced = ReadOutcome {
        columns: vec!["state".into()],
        rows: vec![vec![SqlValue::Text("active".into())]],
    };
    let Ok((statements, _)) = crate::plan_cancel_wake(&wake_id, at(1), &forced).unwrap() else {
        panic!("an active timer wake is cancelled");
    };
    let disabled = legacy_rows(
        &mut connection,
        &statements.into_batch().statements[0].statement,
    )
    .await;
    let timer_read = sqlx::query(include_str!("queries/read_wake.sql"))
        .bind(wake_id.as_str())
        .fetch_all(&mut connection)
        .await
        .unwrap()
        .len();
    let advanced = sqlx::query(include_str!("queries/advance_wake.sql"))
        .bind("done")
        .bind("2026-12-02T10:01:00.000Z")
        .bind(wake_id.as_str())
        .bind(target)
        .bind(due_at)
        .bind(text)
        .bind(state)
        .bind(created_at)
        .bind(updated_at)
        .execute(&mut connection)
        .await
        .unwrap()
        .rows_affected();

    // Assert
    assert_eq!((found, disabled, timer_read, advanced), (0, 0, 0, 0));
    assert!(
        matches!(&not_found, Err(mail::CentralMailRefusal::WakeNotFound { wake_id: named }) if named == &wake_id),
        "{not_found:?}"
    );
    let after = stored(row_sql)
        .bind(wake_id.as_str())
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(after, before);
    assert_eq!(
        shown_state(&mut connection, &mut ids, &wake_id).await,
        WakeState::Active
    );
    let second = run(
        &mut connection,
        &mut ids,
        &creator,
        send(2, "target", "b"),
        at(2),
    )
    .await;
    assert_eq!(
        refused(&second),
        WakeErrorCode::WakeExists,
        "the slot still holds the wake"
    );
}
