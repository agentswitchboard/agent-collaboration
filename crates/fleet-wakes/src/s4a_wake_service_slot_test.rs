//! Operation lookups, the one-wake-per-session slot, change fencing and the first-fire
//! observation against the real migrated Central SQLite schema.
use super::*;

#[tokio::test]
async fn an_operation_is_shown_only_to_its_caller_or_the_owner() {
    let mut connection = store().await;
    register(&mut connection, "target", 1).await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    let created = run(
        &mut connection,
        &mut ids,
        &creator,
        send(1, "target", "check"),
        at(0),
    )
    .await;
    let lookup = |id| operation(json!({"kind": "operationShow", "operationId": op_id(id)}));
    for caller in [creator.clone(), owner()] {
        let WakeAnswer::OperationShown { status, .. } =
            answer(run(&mut connection, &mut ids, &caller, lookup(1), at(1)).await)
        else {
            panic!("expected an operation");
        };
        assert_eq!(
            status,
            WakeOperationStatus::Applied {
                answer: Box::new(answer(created.clone()))
            }
        );
    }
    for (caller, id) in [(as_session("stranger"), 1), (creator, 7)] {
        let WakeAnswer::OperationShown { status, .. } =
            answer(run(&mut connection, &mut ids, &caller, lookup(id), at(1)).await)
        else {
            panic!("expected an operation");
        };
        assert_eq!(status, WakeOperationStatus::NotFound {});
    }
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_operation_receipts"
        )
        .await,
        1,
        "a lookup records nothing"
    );
}

#[tokio::test]
async fn a_taken_slot_is_refused_or_replaced_and_a_moved_change_is_refused() {
    let mut connection = store().await;
    register(&mut connection, "target", 1).await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    let first = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            send(1, "target", "first"),
            at(0),
        )
        .await,
    );
    let taken = run(
        &mut connection,
        &mut ids,
        &as_session("stranger"),
        send(2, "target", "second"),
        at(1),
    )
    .await;
    assert_eq!(refused(&taken), WakeErrorCode::WakeExists);
    let WakeResult::Failed(error) = taken.result else {
        panic!("expected the taken slot to be refused");
    };
    assert_eq!(error.wake_id, Some(first.clone()));

    let mut replace = send(3, "target", "replacement");
    if let WakeOperation::Send { on_existing, .. } = &mut replace {
        *on_existing = workspace_model::s4a_wake_wire::OnExistingWake::Replace;
    }
    let WakeAnswer::Created {
        wake_id: second,
        replaced_wake_id,
        ..
    } = answer(run(&mut connection, &mut ids, &creator, replace, at(1)).await)
    else {
        panic!("expected created");
    };
    assert_eq!(replaced_wake_id, Some(first.clone()));
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_wakes WHERE wake_kind='s4a' AND state='active'"
        )
        .await,
        1
    );

    let stale = json!({"kind": "pause", "operationId": op_id(4), "wakeId": second, "expectedChangeId": op_id(4)});
    assert_eq!(
        refused(&run(&mut connection, &mut ids, &creator, operation(stale), at(2)).await),
        WakeErrorCode::ChangeMoved
    );
    // The caller learns the change to expect from the read contract itself.
    let WakeAnswer::Shown { wake: shown, .. } = answer(
        run(
            &mut connection,
            &mut ids,
            &creator,
            operation(json!({"kind": "show", "wakeId": second})),
            at(2),
        )
        .await,
    ) else {
        panic!("expected shown");
    };
    let WakeAnswer::Listed { wakes, .. } = answer(
        run(
            &mut connection,
            &mut ids,
            &creator,
            operation(json!({"kind": "list", "limit": 50})),
            at(2),
        )
        .await,
    ) else {
        panic!("expected a page");
    };
    let listed = wakes.iter().find(|wake| wake.wake_id == second).unwrap();
    assert_eq!(listed.latest_change_id, shown.latest_change_id);
    let latest = shown.latest_change_id;
    let current = json!({"kind": "pause", "operationId": op_id(5), "wakeId": second, "expectedChangeId": latest});
    assert!(matches!(
        answer(
            run(
                &mut connection,
                &mut ids,
                &creator,
                operation(current.clone()),
                at(2)
            )
            .await
        ),
        WakeAnswer::Paused { .. }
    ));
    // The pause moved the change: the same expectation is now refused.
    let mut moved = current;
    moved["operationId"] = json!(op_id(6));
    assert_eq!(
        refused(&run(&mut connection, &mut ids, &creator, operation(moved), at(3)).await),
        WakeErrorCode::ChangeMoved
    );
}

#[tokio::test]
async fn the_first_fire_wait_sees_where_the_wake_stands_without_waiting() {
    let mut connection = store().await;
    register(&mut connection, "target", 1).await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    let wake_id = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            send(1, "target", "check"),
            at(0),
        )
        .await,
    );
    assert_eq!(
        observe(&mut connection, &creator, &wake_id).await,
        Ok(FirstFireObservation::StillWaiting)
    );
    assert_eq!(
        observe(&mut connection, &as_session("stranger"), &wake_id).await,
        Err(WakeRefusalKind::NotAuthorized)
    );
    let pause = json!({"kind": "pause", "operationId": op_id(2), "wakeId": wake_id});
    run(&mut connection, &mut ids, &creator, operation(pause), at(1)).await;
    assert_eq!(
        observe(&mut connection, &owner(), &wake_id).await,
        Ok(FirstFireObservation::Settled(FirstFireAnswer::Paused {}))
    );
    let cancel = json!({"kind": "cancel", "operationId": op_id(3), "wakeId": wake_id});
    run(
        &mut connection,
        &mut ids,
        &creator,
        operation(cancel),
        at(2),
    )
    .await;
    assert_eq!(
        observe(&mut connection, &creator, &wake_id).await,
        Ok(FirstFireObservation::Settled(FirstFireAnswer::Cancelled {}))
    );
}

async fn observe(
    connection: &mut SqliteConnection,
    caller: &WakeCaller,
    wake_id: &WakeId,
) -> Result<FirstFireObservation, WakeRefusalKind> {
    let mut tx = lent(connection);
    S4aWakeService::in_transaction(&mut tx)
        .observe_first_fire(caller, wake_id)
        .await
        .unwrap()
}
