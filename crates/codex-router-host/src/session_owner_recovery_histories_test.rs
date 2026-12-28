//! Pinned schedules and generated histories that cross controller incarnations.
use super::*;
use crate::session_owner_calls::{CancelTarget, InputAcceptance};
use provider_session_machines::harness_lifecycle::OpenSetup;
use switchboard_session_store::ProviderOperationStore;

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
        assert_ne!(
            owner.registered_for_test().address,
            next.registered_for_test().address
        );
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
        .registered_for_test()
        .handle
        .completion_port()
        .reserve(owner.registered_for_test().address)
        .unwrap();
    owner.preparation_fixture.arm_panics(&[cut]);
    let unsent = cut == Cut::BeforeMark;
    let cancel = unsent.then(|| {
        owner
            .calls_for_test()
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
    assert_ne!(
        owner.registered_for_test().address,
        next.registered_for_test().address
    );
    let before = next.snapshots().borrow().clone();
    late.send(OwnerEvent::ConnectionLost);
    assert!(owner.report_event(OwnerEvent::ConnectionLost).is_err());
    assert_eq!(next.snapshots().borrow().clone(), before);
    assert_eq!(
        rig.owner().registered_for_test().address,
        next.registered_for_test().address
    );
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
    assert_completed_row(&rig, input.operation).await;
    rig.finish().await;
}

#[tokio::test]
async fn panic_after_reply_preserves_completed_row_and_serves_next_prompt() {
    completed_then_panic().await;
}

async fn taken_cancel(by_turn: bool) {
    let setup =
        crate::session_owner_scripted_harness_test::recovery::scripted_watcher_fixture().await;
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
    let failed = owner.registered_for_test().address.incarnation;
    let lane = rig
        .door
        .registry_for_test()
        .session(&rig.target)
        .unwrap()
        .lane;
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
    let successor = rig.owner().registered_for_test().address.incarnation;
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

#[tokio::test]
async fn changing_fast_without_a_pending_caller_seeds_unknown_on_replacement() {
    use provider_session_machines::{
        session_owner::OwnerSetting, session_setting_machine::SettingApplication,
    };

    let rig = Rig::new(|script| {
        let confirmed = setter(load_script(script)).respond("change", catalogue("old"));
        load_script(setter(confirmed))
    })
    .await;
    let old = rig.restore().await;
    rig.set(ProviderSettingName::Fast, "true").await.unwrap();
    let operation = Uuid::now_v7();
    let setting = OwnerSetting {
        kind: Kind::Fast,
        change: RunAttempt {
            generation: generation(&old),
            attempt: SettingApplication(operation),
        },
    };
    // A live receiver permits the writer take. Withdraw it only after the snapshot
    // shows Changing, leaving the same recovery inputs as a callerless companion.
    let receiver = old.calls_for_test().expect_settlement(operation);
    old.admit(Command::Set {
        input: InputId::generate(),
        setting,
        value: SettingValueId("off".into()),
        expected_model: None,
    })
    .await
    .unwrap();
    let before = old.snapshots().borrow().clone();
    let observed = SettingValueId("on".into());
    assert_eq!(
        before
            .settings_catalogue
            .as_ref()
            .unwrap()
            .config_option(Kind::Fast)
            .unwrap()
            .current_value,
        provider_session_machines::ProviderConfigValue::Select("true".into())
    );
    assert_eq!(
        before.in_flight_settings,
        BTreeMap::from([(
            Kind::Fast,
            provider_session_machines::session_owner::InFlightSettingSnapshot {
                application: setting.change.attempt,
                observed: observed.clone(),
            }
        )])
    );
    assert!(before.unresolved_settings.is_empty());
    old.calls_for_test().release_operation(operation);
    assert!(receiver.await.is_err());
    assert!(old.calls_for_test().pending_non_inputs().is_empty());
    close_during_panic(&old).await;
    let replacement = rig.restore().await;
    assert_ne!(
        replacement.registered_for_test().address,
        old.registered_for_test().address
    );
    let after = replacement.snapshots().borrow().clone();
    assert_eq!(
        after.unresolved_settings,
        BTreeMap::from([(
            Kind::Fast,
            UnresolvedSettingSnapshot {
                cause: Cause::OutcomeUnknown,
                observed,
            }
        )])
    );
    assert!(after.settings_block_input);
    rig.finish().await;
}

pub(super) async fn restore_with_followers(
    rig: &Rig,
    owner: &SessionOwnerAddress,
    followers: usize,
    fault: Option<Cut>,
) {
    let id = rig.operation(Operation::ConversationLoad).await;
    if let Some(cut) = fault {
        owner.preparation_fixture.arm_panics(&[cut]);
    }
    let run = RunAttempt {
        generation: SessionGeneration::from_number(1),
        attempt: LoadAttempt(id),
    };
    let load = owner.restore(id, RestoreVia::Load);
    tokio::pin!(load);
    assert!(futures_util::poll!(&mut load).is_pending());
    // Queue every join in this turn before the current-thread owner runs.
    let mut joins: Vec<_> = (0..followers)
        .map(|_| Box::pin(owner.join_restore(Uuid::now_v7(), run)))
        .collect();
    for join in &mut joins {
        assert!(futures_util::poll!(join).is_pending());
    }
    let answer = load.await.unwrap();
    let Reply::RestoreFinished(result) = answer.reply else {
        panic!("expected a restore answer")
    };
    if fault.is_some() {
        assert!(!answer.saved);
        assert_retired(
            result,
            RunAttempt {
                generation: SessionGeneration::UNTRACKED,
                ..run
            },
        );
        for join in joins {
            let follower = join.await.unwrap();
            if fault == Some(Cut::Reply) {
                // Dependents publish before the primary terminal store reply.
                assert_eq!(follower.attempt, run);
                assert_eq!(
                    follower.disposition,
                    RestoreDisposition::Restored {
                        earlier_unanswered: false
                    }
                );
            } else {
                assert_retired(follower, run);
            }
        }
    } else {
        assert_eq!(result.attempt, run);
        assert_eq!(result.phase, RestorePhase::Attempted);
        assert_eq!(
            result.disposition,
            RestoreDisposition::Restored {
                earlier_unanswered: false
            }
        );
        for join in joins {
            assert_eq!(join.await.unwrap(), result);
        }
    }
}

pub(super) async fn cancel_taken_prompt(rig: &Rig, owner: &SessionOwnerAddress, by_turn: bool) {
    let input = prompt_input(owner, rig.operation(Operation::ConversationPrompt).await);
    let handle = owner
        .start_delivery(
            input.clone(),
            content(),
            Command::Prompt {
                input: input.clone(),
                admission: PromptAdmission::Direct,
            },
        )
        .await
        .unwrap();
    assert_eq!(handle.accepted.await.unwrap(), InputAcceptance::Started);
    owner.preparation_fixture.arm_panics(&[Cut::Cancel]);
    let receipt = if by_turn {
        owner.cancel_turn(input.generation, input.turn).await
    } else {
        owner.cancel_operation(input.operation).await
    };
    assert!(matches!(receipt, Err(OwnerDoorError::OwnerStopped)));
    assert_eq!(
        handle.terminal.await.unwrap().reply,
        Reply::InputFinished {
            input,
            remote: RemoteEffect::Unknown
        }
    );
}

pub(super) async fn assert_blocked(owner: &SessionOwnerAddress) {
    let error = owner
        .admit(Command::Prompt {
            input: prompt_input(owner, Uuid::now_v7()),
            admission: PromptAdmission::Direct,
        })
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        OwnerDoorError::Refused {
            rejection: SessionOwnerRejection::Refused(SessionOwnerRefusal::SettingsUnresolved),
            ..
        }
    ));
}

pub(super) fn peer_catalogue(values: &BTreeMap<Kind, &str>) -> Value {
    let options = [
        (Kind::Model,"model",["old","new"]),
        (Kind::Mode,"mode",["ask","plan"]),
        (Kind::Fast,"model_config",["false","true"]),
        (Kind::Effort,"thought_level",["low","high"]),
    ].map(|(kind,category,choices)|json!({
        "id":kind.as_str(),"name":kind.as_str(),"type":"select","category":category,
        "currentValue":values[&kind],"options":choices.map(|value|json!({"value":value,"name":value}))
    }));
    json!({"configOptions":options})
}

pub(super) async fn exhaust_close_executor(old: &SessionOwnerAddress) {
    let failure_guard = old.fail_next_effect_reservation();
    let id = Uuid::now_v7();
    let run = RunAttempt {
        generation: generation(old),
        attempt: CloseAttempt(id),
    };
    let result = old
        .settle(
            id,
            Command::Close {
                generation: run.generation,
                attempt: run.attempt,
            },
        )
        .await
        .unwrap();
    drop(failure_guard);
    assert_eq!(
        result.reply,
        Reply::CloseFinished {
            run,
            outcome: CloseOutcome::OutcomeUnknown
        }
    );
    assert!(!result.saved);
}

pub(super) async fn assert_completed_row(rig: &Rig, id: Uuid) {
    let id = OperationId::try_from(id.to_string()).unwrap();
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
}

pub(super) async fn assert_stale_generation(owner: &SessionOwnerAddress) {
    let barrier = owner
        .admit(Command::AcceptSettings {
            generation: SessionGeneration::UNTRACKED,
        })
        .await;
    assert!(matches!(
        barrier,
        Err(OwnerDoorError::Refused {
            rejection: SessionOwnerRejection::Refused(SessionOwnerRefusal::GenerationChanged),
            ..
        })
    ));
}

#[tokio::test]
async fn lost_settlement_reports_unknown_without_promising_a_gate() {
    let rig = Rig::new(load_script).await;
    let old = rig.restore().await;
    old.preparation_fixture
        .arm_panics(&[Cut::BeforeTake, Cut::Settlement]);

    let failure = rig
        .host
        .settings_set(ProviderSettingsSetRequest {
            target: rig.target.clone(),
            actor: rig.target.clone().into(),
            setting: ProviderSettingName::Model,
            value: "new".into(),
            full_access_approval_id: None,
        })
        .await
        .unwrap_err();

    let replacement = rig.owner();
    assert_ne!(
        old.registered_for_test().address,
        replacement.registered_for_test().address
    );
    assert!(!replacement.snapshots().borrow().settings_block_input);
    assert_eq!(
        failure,
        collaboration_protocol::ProviderSettingsFailure {
            kind: Failure::OutcomeUnknown,
            stage: None,
            target: Some(rig.target.clone()),
            setting: Some(ProviderSettingName::Model),
            value: Some("new".into()),
            advertised: Vec::new(),
            message:
                "session controller stopped before the setting change settled; outcome is unknown"
                    .into(),
        }
    );
    rig.finish().await;
}
