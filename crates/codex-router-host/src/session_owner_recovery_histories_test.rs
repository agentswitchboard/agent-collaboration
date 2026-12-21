//! Pinned schedules and generated histories that cross controller incarnations.
use super::*;
use crate::session_owner_calls::{CancelTarget, InputAcceptance};
use provider_session_machines::harness_lifecycle::OpenSetup;
use reach_test_support::ReachTracker;

async fn create_on_door(
    rig: &Rig,
    operation: OperationId,
) -> Result<OwnerCreateReport, OwnerCreateFailure> {
    rig.store
        .store
        .lock()
        .await
        .admit(ProviderOperationAdmission {
            operation_id: operation.clone(),
            operation_kind: Operation::ConversationCreate,
            binding: ConversationBindingIdentity::ExternalProvider {
                binding: rig.store.binding.clone(),
            },
            admitted_at_ms: 0,
        })
        .await
        .unwrap();
    rig.door
        .create_with_harness(
            rig.target.endpoint.clone(),
            operation,
            OpenSetup {
                cwd: rig.store.path.parent().unwrap().to_owned(),
                work_roots: Default::default(),
                scratch_folder: None,
                mcp_session_auth: None,
            },
            Default::default(),
            Default::default(),
        )
        .await
}

#[tokio::test]
async fn create_panic_retires_provisional_incarnation() {
    let rig = Rig::new(|script| script).await;
    let op = OperationId::generate();
    rig.door
        .preparation_fixture
        .arm_panics(&[Cut::BeforeCreate]);
    assert!(matches!(
        create_on_door(&rig, op.clone()).await,
        Err(OwnerCreateFailure::TransportUnavailable)
    ));
    rig.door.shutdown().await;
    assert!(rig.door.provisional_snapshots_for_test(&op).is_none());
    assert!(rig.door.existing(&rig.target).is_none());
    rig.finish().await;
}

#[tokio::test]
async fn create_owner_after_adoption_and_its_replacement_are_supervised() {
    let rig = Rig::new(|script| {
        let script = script
            .expect_request("create", "session/new", json!({}))
            .respond("create", json!({"sessionId":"recovery"}));
        load_script(load_script(script))
    })
    .await;
    let Ok(created) = create_on_door(&rig, OperationId::generate()).await else {
        panic!("expected adoption")
    };
    assert_eq!(created.session.0, "recovery");
    let mut owner = rig.door.existing(&rig.target).unwrap();
    for count in 1..=2 {
        close_during_panic(&owner).await;
        owner.preparation_fixture.expect_replacements(count).await;
        let next = rig.restore().await;
        assert_ne!(owner.owner.address, next.owner.address);
        owner = next;
    }
    rig.finish().await;
}

async fn input_panic(cut: Cut) {
    let rig = Rig::new(|script| {
        let initial = load_script(script);
        if cut == Cut::AfterTake {
            initial.expect_request("pending", "session/prompt", json!({}))
        } else {
            initial
        }
    })
    .await;
    let owner = rig.restore().await;
    let id = rig.operation(Operation::ConversationPrompt).await;
    let input = prompt_input(&owner, id);
    let late = owner
        .owner
        .handle
        .completion_port()
        .reserve(owner.owner.address)
        .unwrap();
    owner.preparation_fixture.arm_panics(&[cut]);
    let unsent = cut == Cut::BeforeMark;
    let cancel = unsent.then(|| {
        owner
            .calls
            .expect_cancel(CancelTarget::Operation(id))
            .unwrap()
    });
    let settled = owner
        .submit_input(input.clone(), content(), PromptAdmission::Direct)
        .await
        .unwrap();
    if let Some(cancel) = cancel {
        assert_eq!(
            settled.reply,
            Reply::InputUnsent {
                input,
                reason: RevokeReason::ConnectionLost
            }
        );
        assert_eq!(cancel.await.unwrap(), Err(RevokeReason::ConnectionLost));
    } else {
        assert_eq!(
            settled.reply,
            Reply::InputFinished {
                input,
                remote: RemoteEffect::Unknown
            }
        );
    }
    let next = rig.owner();
    assert_ne!(owner.owner.address, next.owner.address);
    let before = next.snapshots().borrow().clone();
    late.send(OwnerEvent::ConnectionLost);
    assert!(owner.report_event(OwnerEvent::ConnectionLost).is_err());
    assert_eq!(next.snapshots().borrow().clone(), before);
    assert_eq!(rig.owner().owner.address, next.owner.address);
    owner.preparation_fixture.expect_replacements(1).await;
    rig.finish().await;
}

#[tokio::test]
async fn panic_before_mark_answers_unsent_and_rejects_stale_events() {
    input_panic(Cut::BeforeMark).await;
}

#[tokio::test]
async fn panic_after_writer_take_answers_unknown() {
    input_panic(Cut::AfterTake).await;
}

async fn completed_then_panic() {
    let rig =
        Rig::new(|script| prompt_script(load_script(prompt_script(load_script(script))))).await;
    let owner = rig.restore().await;
    let completed = rig.prompt(&owner).await;
    close_during_panic(&owner).await;
    let fresh = rig.restore().await;
    let next = rig.prompt(&fresh).await;
    let Reply::PromptCompleted { input, .. } = completed else {
        panic!("original prompt did not complete")
    };
    let Reply::PromptCompleted {
        input: following, ..
    } = next
    else {
        panic!("replacement prompt did not complete")
    };
    assert_ne!(input.input, following.input);
    let id = OperationId::try_from(input.operation.to_string()).unwrap();
    let row = rig
        .store
        .store
        .lock()
        .await
        .inspect(&id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        row.stage,
        collaboration_protocol::ProviderOperationStage::Terminal
    );
    assert_eq!(
        row.effect,
        collaboration_protocol::ProviderOperationEffect::Applied
    );
    rig.finish().await;
}

#[tokio::test]
async fn panic_after_reply_preserves_completed_row_and_serves_next_prompt() {
    completed_then_panic().await;
}

async fn taken_cancel(by_turn: bool) {
    let setup = SessionOwnerDoor::scripted_watcher_fixture().await;
    let owner = setup.owner();
    let (input, handle) = setup.start_watcher_turn(&owner).await;
    assert_eq!(handle.accepted.await.unwrap(), InputAcceptance::Started);
    setup.preparation.arm_panics(&[Cut::Cancel]);
    let answer = if by_turn {
        owner.cancel_turn(input.generation, input.turn).await
    } else {
        owner.cancel_operation(input.operation).await
    };
    assert!(matches!(answer, Err(OwnerDoorError::OwnerStopped)));
    assert_eq!(
        handle.terminal.await.unwrap().reply,
        Reply::InputFinished {
            input,
            remote: RemoteEffect::Unknown
        }
    );
    setup.preparation.assert_panics_consumed();
    setup.door.shutdown().await;
}

#[tokio::test]
async fn taken_turn_and_operation_cancel_have_no_false_unsent_receipt() {
    taken_cancel(true).await;
    taken_cancel(false).await;
}

#[tokio::test]
async fn panic_orders_unsent_cleanup_before_first_successor_write() {
    use crate::session_store_lane::{MarkedInput, SessionStoreSettlement, SessionStoreWrite};
    use collaboration_protocol::{
        ProviderOperationEffect as Effect, ProviderOperationStage as Stage,
    };
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

    let rig =
        Rig::new(|script| load_script(script).expect_request("taken", "session/prompt", json!({})))
            .await;
    let owner = rig.restore().await;
    let failed = owner.owner.address.incarnation;
    let lane = rig.door.registry.session(&rig.target).unwrap().lane;
    let mark = |id: Uuid| MarkedInput {
        input: InputId::generate(),
        operation: OperationId::try_from(id.to_string()).unwrap(),
    };
    let unsent = mark(rig.operation(Operation::ConversationPrompt).await);
    let next = mark(rig.operation(Operation::ConversationPrompt).await);
    assert!(
        matches!(lane.offer(failed,SessionStoreWrite::MarkDispatch(unsent.clone())).unwrap().settlement().await,
        Ok(SessionStoreSettlement::Operation(row)) if row.stage == Stage::MayHaveDispatched)
    );
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&rig.store.path))
            .await
            .unwrap();
    sqlx::query("CREATE TABLE recovery_witness (successor TEXT PRIMARY KEY, prior TEXT NOT NULL)")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO recovery_witness VALUES (?,?)")
        .bind(next.operation.as_str())
        .bind(unsent.operation.as_str())
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER require_cleanup BEFORE UPDATE ON provider_operations
        WHEN EXISTS (SELECT 1 FROM recovery_witness w WHERE w.successor = NEW.operation_id
        AND NOT EXISTS (SELECT 1 FROM provider_operations p WHERE p.operation_id = w.prior
        AND p.stage = 'terminal' AND p.effect = 'none' AND p.reconciliation_state = 'confirmed'))
        BEGIN SELECT RAISE(ABORT, 'missing failed owner cleanup'); END",
    )
    .execute(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();

    let (paused, release) = owner.preparation_fixture.pause_before_recovery();
    owner.preparation_fixture.arm_panics(&[Cut::AfterTake]);
    let prompt = rig.prompt(&owner);
    tokio::pin!(prompt);
    tokio::select! {
        reached = paused => reached.unwrap(),
        reply = &mut prompt => panic!("premature reply {reply:?}"),
    }
    let held = rig.store.store.lock().await;
    release.send(()).unwrap();
    owner.preparation_fixture.expect_replacements(1).await;
    let successor = rig.owner().owner.address.incarnation;
    let write = lane
        .offer(successor, SessionStoreWrite::MarkDispatch(next.clone()))
        .unwrap()
        .settlement();
    tokio::pin!(write);
    assert!(futures_util::poll!(&mut write).is_pending());
    drop(held);
    assert!(
        matches!(write.await, Ok(SessionStoreSettlement::Operation(row))
        if row.operation_id == next.operation && row.stage == Stage::MayHaveDispatched)
    );
    let Reply::InputFinished {
        input,
        remote: RemoteEffect::Unknown,
    } = prompt.await
    else {
        panic!("lost taken input")
    };
    let mut reopened = ProviderOperationStore::open(&rig.store.path).await.unwrap();
    let taken = OperationId::try_from(input.operation.to_string()).unwrap();
    for (id, stage, effect) in [
        (taken, Stage::MayHaveDispatched, Effect::Unknown),
        (unsent.operation, Stage::Terminal, Effect::None),
    ] {
        let row = reopened.inspect(&id).await.unwrap().unwrap();
        assert_eq!((row.stage, row.effect), (stage, effect));
    }
    rig.finish().await;
}

async fn executor_failure(count: usize) {
    let setup = SessionOwnerDoor::scripted_watcher_fixture().await;
    for index in 1..=count {
        let owner = setup.owner();
        let (input, handle) = setup.start_watcher_turn(&owner).await;
        assert_eq!(handle.accepted.await.unwrap(), InputAcceptance::Started);
        owner
            .fail_scripted_owner_for_watcher(input.generation)
            .await;
        assert_eq!(
            handle.terminal.await.unwrap().reply,
            Reply::InputFinished {
                input,
                remote: RemoteEffect::Unknown
            }
        );
        setup.preparation.expect_replacements(index).await;
        let successor = setup.owner();
        assert_ne!(successor.owner.address, owner.owner.address);
        let restored = setup.restore_settlement(&successor).await;
        assert!(matches!(
            restored.reply,
            Reply::RestoreFinished(RestoreResult {
                disposition: RestoreDisposition::Restored { .. },
                ..
            })
        ));
    }
    setup.door.shutdown().await;
}

// Each history drives a real owner. Its expected replies and gates come from R35/R36,
// independent of the registry's slot classifier and the setting reducer.
#[test]
fn generated_controller_recovery_histories() {
    use hegel::generators as gs;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reach = ReachTracker::new(&[
        "panic_before_send_unsent",
        "panic_after_take_unknown",
        "panic_after_reply_unaffected",
        "double_failure_replacement",
        "setting_unsent_unavailable",
        "setting_taken_outcome_unknown_holds_prompts",
        "preexisting_outcome_unknown_preserved",
        "preexisting_definite_failure_preserved_and_accepted",
        "hold_cleared_not_resurrected_after_second_panic",
        "close_outcome_unknown",
        "restore_and_dependent_retired_unknown",
        "cancel_taken_owner_stopped",
        "stale_late_event_ignored",
        "executor_failure_replaced",
    ]);
    let mut histories = 0;
    hegel::Hegel::new(|case| {
        let scenario = case.draw(gs::integers::<u8>().max_value(9));
        let repeated = case.draw(gs::booleans());
        let followers = case.draw(gs::integers::<usize>().min_value(1).max_value(24));
        runtime.block_on(async {
            match scenario {
                0 | 1 => {
                    let before = scenario == 0;
                    input_panic(if before {
                        Cut::BeforeMark
                    } else {
                        Cut::AfterTake
                    })
                    .await;
                    reach.mark(if before {
                        "panic_before_send_unsent"
                    } else {
                        "panic_after_take_unknown"
                    });
                    reach.mark("stale_late_event_ignored");
                }
                2 => {
                    completed_then_panic().await;
                    reach.mark("panic_after_reply_unaffected");
                    reach.mark("close_outcome_unknown");
                }
                3 | 4 => {
                    let taken = scenario == 4;
                    pre_ack_setting(taken, taken && repeated).await;
                    reach.mark(if taken {
                        "setting_taken_outcome_unknown_holds_prompts"
                    } else {
                        "setting_unsent_unavailable"
                    });
                    if taken && repeated {
                        reach.mark("double_failure_replacement");
                    }
                }
                5 | 6 => {
                    let definite = scenario == 6;
                    preserved_setting(definite, repeated).await;
                    reach.mark(if definite {
                        "preexisting_definite_failure_preserved_and_accepted"
                    } else {
                        "preexisting_outcome_unknown_preserved"
                    });
                    reach.mark("hold_cleared_not_resurrected_after_second_panic");
                }
                7 => {
                    lost_restore(
                        if repeated {
                            Cut::Dependent
                        } else {
                            Cut::ReadSetup
                        },
                        followers,
                    )
                    .await;
                    reach.mark("restore_and_dependent_retired_unknown");
                }
                8 => {
                    taken_cancel(repeated).await;
                    reach.mark("cancel_taken_owner_stopped");
                }
                _ => {
                    executor_failure(if repeated { 2 } else { 1 }).await;
                    reach.mark("executor_failure_replaced");
                }
            }
        });
        histories += 1;
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("{histories} completed histories, {reach:?}");
    assert!(histories >= 300);
    reach.assert_all_reached();
}
