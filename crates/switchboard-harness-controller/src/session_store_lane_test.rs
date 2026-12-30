use super::*;
use switchboard_session_store::store_fixture::StoreFixture;
use uuid::Uuid;

fn owner() -> OwnerIncarnation {
    OwnerIncarnation(Uuid::now_v7())
}

#[tokio::test(flavor = "current_thread")]
async fn lane_stop_releases_backlog_and_retains_a_submitted_commit() {
    use crate::operation_machines::operation_record_machine::OperationRecord;
    use crate::provider_operation_custody::OperationLifecycle;
    use collaboration_protocol::{
        ConversationBindingIdentity, ProviderOperationKind, ProviderOperationStage,
    };

    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = fixture.record_session("lane-stop").await;
    let first = OperationId::generate();
    let queued = OperationId::generate();
    let first_live = Arc::new(OperationLifecycle::new(
        OperationRecord::Admitted { queued: false },
        Arc::new(Notify::new()),
    ));
    let queued_live = Arc::new(OperationLifecycle::new(
        OperationRecord::Admitted { queued: false },
        Arc::new(Notify::new()),
    ));
    let binding = Arc::new(BindingUncertainty::default());
    let lifecycles = BTreeMap::from([
        (first.clone(), first_live.clone()),
        (queued.clone(), queued_live.clone()),
    ]);
    binding.lane_custody.get_or_init(|| {
        Arc::new(move |_, operation| lifecycles.get(operation)?.begin_lane_write(Arc::new(|| {})))
    });
    let mut store = fixture.store.lock().await;
    for operation in [&first, &queued] {
        store
            .admit(ProviderOperationAdmission {
                operation_id: operation.clone(),
                operation_kind: ProviderOperationKind::ConversationPrompt,
                binding: ConversationBindingIdentity::ExternalProvider {
                    binding: fixture.binding.clone(),
                },
                admitted_at_ms: 0,
            })
            .await
            .expect("write admission");
    }
    let mut commit = store.pause_next_admission_after_commit_for_test();
    drop(store);

    let owner = owner();
    let (lane, runner) = SessionStoreLane::with_binding(
        owner,
        target,
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        fixture.clock,
        Arc::new(std::sync::OnceLock::from(binding)),
    );
    let terminal = |operation: OperationId| SessionStoreWrite::Terminal {
        operation,
        effect: ProviderOperationEffect::None,
        reconciliation: ProviderReconciliationState::Confirmed,
        stop_reason: None,
        recovery: UnknownRecovery::Blocks,
        cancelled_input: None,
    };
    let first_ticket = lane
        .offer(owner, terminal(first))
        .expect("accept active writer");
    let queued_ticket = lane
        .offer(owner, terminal(queued.clone()))
        .expect("accept backlog");
    assert!(!first_live.finish_host(CustodyEnd::NoWrite));
    assert!(!queued_live.finish_host(CustodyEnd::NoWrite));
    let task = tokio::spawn(runner.run(CancellationToken::new()));
    commit.reached().await;
    task.abort();
    assert!(task.await.expect_err("stop the lane runner").is_cancelled());

    assert!(
        !queued_live.state().custody.holds_custody(),
        "stopped lane stranded its queued ticket"
    );
    assert!(matches!(
        queued_ticket.settlement().await,
        Err(SessionStoreWaitError::Stopped)
    ));
    assert!(matches!(
        lane.offer(owner, terminal(queued.clone())),
        Err(SessionStoreOfferError::Stopped)
    ));
    assert!(
        first_live.state().custody.holds_custody(),
        "the committed write still has no receipt"
    );
    assert!(
        fixture.store.try_lock().is_err(),
        "the submitted writer still holds SQLite"
    );
    commit.release();
    assert!(matches!(
        first_ticket.settlement().await,
        Ok(SessionStoreSettlement::Operation(_))
    ));
    assert!(!first_live.state().custody.holds_custody());
    let untouched = fixture
        .store
        .lock()
        .await
        .inspect(&queued)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(untouched.stage, ProviderOperationStage::Admitted);
}

#[tokio::test(flavor = "current_thread")]
async fn a_refused_first_queue_mark_cannot_settle_an_existing_operation() {
    use collaboration_protocol::{ConversationBindingIdentity, ProviderOperationKind};

    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let original = fixture.record_session("original").await;
    let queued = fixture.record_session("queued").await;
    let admission = ProviderOperationAdmission {
        operation_id: OperationId::generate(),
        operation_kind: ProviderOperationKind::ConversationPrompt,
        binding: ConversationBindingIdentity::ExternalProvider {
            binding: fixture.binding.clone(),
        },
        admitted_at_ms: 0,
    };
    let original_record = fixture
        .store
        .lock()
        .await
        .admit_queued_prompt_at_dispatch(admission.clone(), &original, 0)
        .await
        .expect("original operation written");
    let operation = admission.operation_id.clone();
    let owner = owner();
    let (lane, runner) = SessionStoreLane::new(
        owner,
        queued,
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        fixture.clock.clone(),
    );
    lane.defer_queued_admission(owner, admission)
        .expect("held in memory");
    let mark = lane
        .offer(
            owner,
            SessionStoreWrite::MarkDispatch(MarkedInput {
                operation: operation.clone(),
                input: InputId::generate(),
            }),
        )
        .expect("first mark accepted");
    let terminal = lane
        .offer(
            owner,
            SessionStoreWrite::Terminal {
                operation: operation.clone(),
                effect: ProviderOperationEffect::None,
                reconciliation: ProviderReconciliationState::Confirmed,
                stop_reason: None,
                recovery: UnknownRecovery::Blocks,
                cancelled_input: None,
            },
        )
        .expect("known unsent cleanup accepted behind the mark");
    let stop = CancellationToken::new();
    let task = tokio::spawn(runner.run(stop.clone()));
    assert!(matches!(
        mark.settlement().await,
        Err(SessionStoreWaitError::Store(
            SessionStoreError::TransitionConflict
        ))
    ));
    assert!(matches!(
        terminal.settlement().await,
        Ok(SessionStoreSettlement::MarkNeverWritten)
    ));
    assert_eq!(
        fixture
            .store
            .lock()
            .await
            .inspect(&operation)
            .await
            .expect("row inspection"),
        Some(original_record)
    );
    stop.cancel();
    task.await.expect("lane stopped");
}

#[tokio::test(flavor = "current_thread")]
async fn unknown_terminal_offer_blocks_the_next_owner_even_after_its_write_fails() {
    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let a = fixture.record_session("a").await;
    let b = fixture.record_session("b").await;
    let (old, successor, b_owner) = (owner(), owner(), owner());
    let permit = Arc::new(BindingUncertainty::default());
    assert!(permit.outcomes.set(Mutex::new(Default::default())).is_ok());
    let binding = Arc::new(std::sync::OnceLock::from(permit));
    let (a_lane, a_runner) = SessionStoreLane::with_binding(
        old,
        a,
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        fixture.clock.clone(),
        binding.clone(),
    );
    let (b_lane, _b_runner) = SessionStoreLane::with_binding(
        b_owner,
        b,
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        fixture.clock.clone(),
        binding,
    );
    let mark = || MarkedInput {
        input: InputId::new(Uuid::now_v7().to_string()).expect("fixture input"),
        operation: OperationId::generate(),
    };

    let held = fixture.store.lock().await;
    let terminal = a_lane
        .offer(
            old,
            SessionStoreWrite::Terminal {
                operation: OperationId::generate(),
                effect: ProviderOperationEffect::Unknown,
                reconciliation: ProviderReconciliationState::Unresolved,
                stop_reason: None,
                recovery: UnknownRecovery::Blocks,
                cancelled_input: None,
            },
        )
        .expect("accept terminal while persistence is held");
    let handover = a_lane
        .handover(old, successor, Vec::new())
        .expect("handover");
    assert!(matches!(
        a_lane.offer(successor, SessionStoreWrite::MarkDispatch(mark())),
        Err(SessionStoreOfferError::EarlierOutcomeUnknown { .. })
    ));
    assert!(a_lane.accepted_marks(successor).is_empty());
    assert!(
        b_lane
            .offer(b_owner, SessionStoreWrite::MarkDispatch(mark()))
            .is_ok()
    );

    drop(held);
    let stop = CancellationToken::new();
    let run = tokio::spawn(a_runner.run(stop.clone()));
    assert!(matches!(
        terminal.settlement().await,
        Err(SessionStoreWaitError::Store(SessionStoreError::NotFound))
    ));
    handover
        .barrier
        .settlement()
        .await
        .expect("handover drained");
    assert!(matches!(
        a_lane.offer(successor, SessionStoreWrite::MarkDispatch(mark())),
        Err(SessionStoreOfferError::EarlierOutcomeUnknown { .. })
    ));
    stop.cancel();
    run.await.expect("lane stopped");
}

#[tokio::test(flavor = "current_thread")]
async fn handover_orders_a_held_confirmed_write_before_the_replacement_setup_read() {
    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = fixture.record_session("session").await;
    let (old, replacement) = (owner(), owner());
    let (lane, runner) = SessionStoreLane::new(
        old,
        target,
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        fixture.clock.clone(),
    );
    let write = lane
        .offer(old, SessionStoreWrite::SaveMode("confirmed".into()))
        .expect("accepted");
    // The lane worker is held before it can acquire the shared store.
    let handover = lane
        .handover(old, replacement, Vec::new())
        .expect("insert handover");
    assert!(matches!(
        lane.offer(old, SessionStoreWrite::SaveMode("obsolete".into())),
        Err(SessionStoreOfferError::Replaced)
    ));
    let read = lane.read_setup(replacement).expect("new owner can enqueue");

    let stop = CancellationToken::new();
    let run = tokio::spawn(runner.run(stop.clone()));
    assert!(matches!(
        write.settlement().await,
        Ok(SessionStoreSettlement::ModeSaved)
    ));
    assert!(matches!(
        handover.barrier.settlement().await,
        Ok(SessionStoreSettlement::HandedOver)
    ));
    let SessionStoreSettlement::Setup(Some(setup)) =
        read.wait().await.expect("read behind barrier")
    else {
        panic!("new owner must see the saved setup");
    };
    assert_eq!(setup.resume.requested_mode.as_deref(), Some("confirmed"));
    stop.cancel();
    run.await.expect("lane drained");
}

#[tokio::test(flavor = "current_thread")]
async fn an_a_local_stall_allows_b_progress_while_a_shared_store_stall_honors_l() {
    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let a = fixture.record_session("a").await;
    let b = fixture.record_session("b").await;
    let (a_owner, b_owner) = (owner(), owner());
    let (a_lane, a_runner) = SessionStoreLane::new(
        a_owner,
        a,
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        fixture.clock.clone(),
    );
    let (b_lane, b_runner) = SessionStoreLane::new(
        b_owner,
        b.clone(),
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        fixture.clock.clone(),
    );
    let a_held = a_lane
        .offer(a_owner, SessionStoreWrite::SaveMode("a waiting".into()))
        .expect("A accepted");
    let stop = CancellationToken::new();
    let b_task = tokio::spawn(b_runner.run(stop.clone()));

    let SessionStoreSettlement::Setup(Some(record)) = b_lane
        .read_setup(b_owner)
        .expect("B accepted")
        .wait()
        .await
        .expect("B completes while A is local")
    else {
        panic!("B needs its setup")
    };
    assert_eq!(record.target, b);
    let shared = fixture.store.lock().await;
    let b_write = b_lane
        .offer(b_owner, SessionStoreWrite::SaveMode("b late".into()))
        .expect("B write accepted");
    let b_wait = tokio::spawn(b_write.wait());
    fixture
        .clock
        .not_due_check_now(ClockInstant::ZERO.after(STORE_WAIT))
        .await;
    fixture
        .clock
        .advance(STORE_WAIT)
        .expect("advance the shared clock");
    let failed = b_wait
        .await
        .expect("B caller returned")
        .expect_err("a shared-store stall times out");
    assert!(matches!(failed, SessionStoreWaitError::Elapsed));
    assert_eq!(failed.to_string(), "the store didn't respond in time");
    drop(shared);

    // The timeout did not remove the accepted B write.
    let SessionStoreSettlement::Setup(Some(late)) = b_lane
        .read_setup(b_owner)
        .expect("later read")
        .wait()
        .await
        .expect("after the store resumes")
    else {
        panic!("B setup must remain")
    };
    assert_eq!(late.resume.requested_mode.as_deref(), Some("b late"));
    let a_task = tokio::spawn(a_runner.run(stop.clone()));
    assert!(matches!(
        a_held.settlement().await,
        Ok(SessionStoreSettlement::ModeSaved)
    ));
    stop.cancel();
    a_task.await.expect("A stopped");
    b_task.await.expect("B stopped");
}

#[tokio::test]
async fn setup_read_distinguishes_an_absent_record_from_a_close_and_reopen() {
    use switchboard_session_store_contracts::SessionDesiredState;
    let fixture = StoreFixture::new(Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = SessionRef {
        endpoint: fixture.binding.endpoint.clone(),
        session_id: "new-copy".to_owned().try_into().unwrap(),
    };
    let incarnation = owner();
    let (lane, runner) = SessionStoreLane::new(
        incarnation,
        target.clone(),
        Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        fixture.clock.clone(),
    );
    let stop = CancellationToken::new();
    let run = tokio::spawn(runner.run(stop.clone()));
    let read = || lane.read_setup(incarnation).unwrap().settlement();
    assert!(matches!(
        read().await,
        Ok(SessionStoreSettlement::Setup(None))
    ));
    assert_eq!(fixture.record_session("new-copy").await, target);
    let closed = SessionDesiredState::Closed { closed_at_ms: 3 };
    assert!(
        fixture
            .store
            .lock()
            .await
            .set_session_desired_state(&target, closed, 3)
            .await
            .unwrap()
    );
    assert!(matches!(
        read().await,
        Ok(SessionStoreSettlement::SetupClosed)
    ));
    assert!(
        fixture
            .store
            .lock()
            .await
            .set_session_desired_state(&target, SessionDesiredState::Open, 4)
            .await
            .unwrap()
    );
    assert!(
        matches!(read().await, Ok(SessionStoreSettlement::Setup(Some(setup))) if setup.target == target && setup.desired_state == SessionDesiredState::Open)
    );
    stop.cancel();
    run.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn saved_model_and_effort_follow_ordered_settings_and_the_next_restore() {
    let fixture = StoreFixture::new(Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = fixture.record_session("selection").await;
    let current = owner();
    let (lane, runner) = SessionStoreLane::new(
        current,
        target,
        Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        fixture.clock.clone(),
    );
    let stop = CancellationToken::new();
    let run = tokio::spawn(runner.run(stop.clone()));
    for (model, effort, expected_model, expected_effort) in [
        (Some("sonnet"), Some("low"), "sonnet", Some("low")),
        (None, Some("high"), "sonnet", Some("high")),
        (Some("sonnet"), None, "sonnet", Some("high")),
        (Some("haiku"), None, "haiku", None),
    ] {
        let write = lane
            .offer(
                current,
                SessionStoreWrite::SaveSelection {
                    model: model.map(str::to_owned),
                    effort: effort.map(str::to_owned),
                },
            )
            .expect("enqueue selection");
        let read = lane.read_setup(current).expect("read behind write");
        assert!(matches!(
            write.settlement().await,
            Ok(SessionStoreSettlement::SelectionSaved)
        ));
        let SessionStoreSettlement::Setup(Some(setup)) = read.wait().await.expect("read setup")
        else {
            panic!("restore must see the saved session")
        };
        assert_eq!(
            setup.resume.requested_model.as_deref(),
            Some(expected_model)
        );
        assert_eq!(setup.resume.requested_effort.as_deref(), expected_effort);
    }
    stop.cancel();
    run.await.expect("lane drained");
}
