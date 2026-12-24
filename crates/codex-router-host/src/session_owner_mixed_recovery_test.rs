use super::*;
use switchboard_harness_contracts::{ReservedReply, WorkReply};

struct NoProviderReply;

impl ReservedReply<WorkReply> for NoProviderReply {
    fn send(self: Box<Self>, reply: WorkReply) {
        panic!("unexpected provider response during recovery: {reply:?}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn real_mixed_failure_after_take_settles_taken_unknown_never_taken_unsent_and_orders_cleanup_ahead_of_replacement()
 {
    use crate::{
        session_owner_registry::{
            FailedOwnerInput, SessionOwnerRegistry, SessionOwnerRegistryError,
        },
        session_store_lane::{MarkedInput, SessionStoreSettlement, SessionStoreWrite},
    };
    use acp_client_runtime::owner_wire::recovery_fixture::{
        offer_prompt, recovery_wire, take_prompt,
    };
    use provider_session_machines::{
        harness_lifecycle::SlotEvidence,
        session_owner::{AuthorizationTarget, DispatchAuthorization, DispatchResult},
    };
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    use switchboard_harness_controller::session_owner_task::OwnerMailboxUnavailable;

    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = fixture.record_session("mixed-kept-ledger").await;
    let registry = SessionOwnerRegistry::new(
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        fixture.clock.clone(),
        NonZeroUsize::MIN,
        NonZeroUsize::MIN,
    );
    let connection = ConnectionEpoch(Uuid::now_v7());
    let registration = registry.get_or_insert(target.clone(), connection);
    let (old, lane_task) = registration
        .launch
        .expect("owner and per-session store lane");
    let lane = registration.session.lane;
    let stopped = CancellationToken::new();
    let lane_worker = tokio::spawn(lane_task.run(stopped.clone()));
    let failed = old.owner.address.incarnation;

    let mut marks = Vec::new();
    for _ in 0..3 {
        let operation =
            record_operation(&fixture, &target, ProviderOperationKind::ConversationPrompt).await;
        marks.push(MarkedInput {
            input: InputId::generate(),
            operation: OperationId::try_from(operation.to_string()).expect("prompt operation ID"),
        });
    }
    let [taken, never_taken, next]: [MarkedInput; 3] =
        marks.try_into().expect("three exact prompts");
    for mark in [&taken, &never_taken] {
        assert!(matches!(
            lane.offer(failed, SessionStoreWrite::MarkDispatch(mark.clone()))
                .expect("old owner accepted the mark").settlement().await,
            Ok(SessionStoreSettlement::Operation(row)) if row.stage == ProviderOperationStage::MayHaveDispatched
                && row.effect == ProviderOperationEffect::Unknown
        ));
    }

    let (wire, mut writer) = recovery_wire(Arc::new(acp_provider_adapters::StandardAcpBehavior));
    let session = String::from(target.session_id.clone());
    let run = TransportRun {
        incarnation: failed,
        generation: provider_session_machines::SessionGeneration::from_number(1),
    };
    wire.open_route(run, session.clone());
    assert!(wire.activate_route(run));
    let authorization = |mark: &MarkedInput, authorization_seq| DispatchAuthorization {
        incarnation: failed,
        run: run.generation,
        input_id: mark.input.clone(),
        authorization_seq,
        target: AuthorizationTarget::NewTurn,
    };
    let first = authorization(&taken, 1);
    let second = authorization(&never_taken, 2);
    let first_turn = TurnId(Uuid::now_v7());
    wire.apply_membership(
        failed,
        provider_session_machines::session_owner::TurnMembership::Provisional {
            run: run.generation,
            turn: first_turn,
        },
    );
    offer_prompt(
        &wire,
        first.clone(),
        first_turn,
        session.clone(),
        Box::new(NoProviderReply),
    )
    .expect("offer P1");
    assert_eq!(
        take_prompt(&wire, &first),
        Ok(DispatchResult::Taken(first.clone()))
    );
    assert_eq!(
        writer.try_recv().expect("P1 reached the writer"),
        Some(taken.input.clone())
    );
    offer_prompt(
        &wire,
        second.clone(),
        TurnId(Uuid::now_v7()),
        session,
        Box::new(NoProviderReply),
    )
    .expect("offer P2");
    assert!(matches!(
        writer.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));

    // The first successor update checks the preceding cleanup in SQLite itself.
    // Awaiting tickets in a chosen order alone would not prove write ordering.
    let mut observer =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&fixture.path))
            .await
            .expect("open SQLite ordering witness");
    sqlx::query(
        "CREATE TABLE test_owner_handover (successor_operation TEXT PRIMARY KEY, cleanup_operation TEXT NOT NULL)",
    )
    .execute(&mut observer)
    .await
    .expect("create the test-local operation pair table");
    sqlx::query("INSERT INTO test_owner_handover VALUES (?, ?)")
        .bind(next.operation.as_str())
        .bind(never_taken.operation.as_str())
        .execute(&mut observer)
        .await
        .expect("record the exact operation pair");
    sqlx::query(
        "CREATE TRIGGER require_failed_owner_cleanup
         BEFORE UPDATE ON provider_operations
         WHEN EXISTS (
             SELECT 1 FROM test_owner_handover AS witness
             WHERE witness.successor_operation = NEW.operation_id
             AND NOT EXISTS (
                 SELECT 1 FROM provider_operations AS prior
                 WHERE prior.operation_id = witness.cleanup_operation AND prior.stage = 'terminal'
                 AND prior.effect = 'none' AND prior.reconciliation_state = 'confirmed'
             )
         ) BEGIN SELECT RAISE(ABORT, 'replacement wrote ahead of failed owner cleanup'); END",
    )
    .execute(&mut observer)
    .await
    .expect("install SQLite ordering assertion");
    observer
        .close()
        .await
        .expect("close the witness connection");

    let held_store = fixture.store.lock().await;
    drop(old.task);
    assert!(matches!(
        old.owner.handle.try_submit(
            old.owner.address,
            SessionOwnerCommand::Restore {
                attempt: LoadAttempt(Uuid::now_v7()),
                via: RestoreVia::Load,
            }
        ),
        Err(OwnerMailboxUnavailable::Stopped)
    ));

    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };
    let competing = Barrier::new(2);
    let evidence_reads = AtomicUsize::new(0);
    let replace = || {
        competing.wait();
        registry.replace_failed_with(
            &target,
            failed,
            connection,
            BTreeSet::new(),
            |incarnation, inputs| {
                evidence_reads.fetch_add(1, Ordering::SeqCst);
                wire.abandon_incarnation(incarnation, inputs)
            },
        )
    };
    let (first_attempt, second_attempt) = std::thread::scope(|scope| {
        let first = scope.spawn(replace);
        let second = scope.spawn(replace);
        (
            first.join().expect("first contender"),
            second.join().expect("second contender"),
        )
    });
    assert_eq!(evidence_reads.load(Ordering::SeqCst), 1);
    let settled = match (first_attempt, second_attempt) {
        (Ok(winner), Err(SessionOwnerRegistryError::Replaced))
        | (Err(SessionOwnerRegistryError::Replaced), Ok(winner)) => winner,
        _ => panic!("exactly one contender must replace the failed owner"),
    };
    assert_eq!(
        settled.slot_evidence,
        BTreeMap::from([
            (
                taken.input.clone(),
                OwnerInputEvidence::Taken {
                    slots: vec![(first.clone(), SlotEvidence::Taken)]
                }
            ),
            (
                never_taken.input.clone(),
                OwnerInputEvidence::Withdrawn {
                    slots: vec![(second.clone(), SlotEvidence::Revoked)]
                }
            ),
        ])
    );
    assert_eq!(settled.inputs.len(), 2);
    assert!(
        settled
            .inputs
            .contains(&FailedOwnerInput::PotentiallyApplied(taken.clone()))
    );
    assert!(
        settled
            .inputs
            .contains(&FailedOwnerInput::KnownUnsent(never_taken.clone()))
    );
    assert_eq!(
        take_prompt(&wire, &first),
        Ok(DispatchResult::AlreadyTaken(first))
    );
    assert_eq!(
        take_prompt(&wire, &second),
        Ok(DispatchResult::DefinitelyUnsent(second))
    );
    assert!(matches!(
        writer.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));

    let successor = settled.replacement.owner.address;
    assert_eq!(
        registry
            .session(&target)
            .expect("registered successor")
            .owner
            .address,
        successor
    );
    let successor_write = lane
        .offer(
            successor.incarnation,
            SessionStoreWrite::MarkDispatch(next.clone()),
        )
        .expect("successor work queued while old cleanup is held");
    let committed = successor_write.settlement();
    tokio::pin!(committed);
    assert!(futures_util::poll!(&mut committed).is_pending());
    drop(held_store);
    assert!(
        matches!(committed.await, Ok(SessionStoreSettlement::Operation(row))
        if row.operation_id == next.operation && row.stage == ProviderOperationStage::MayHaveDispatched)
    );
    let [(cleaned_mark, cleaned)]: [(_, _); 1] = settled
        .handover
        .cleanups
        .try_into()
        .ok()
        .expect("only the never-taken mark needs cleanup");
    assert_eq!(cleaned_mark, never_taken);
    assert!(
        matches!(cleaned.settlement().await, Ok(SessionStoreSettlement::Operation(row))
        if row.operation_id == never_taken.operation && row.stage == ProviderOperationStage::Terminal)
    );
    assert!(matches!(
        settled.handover.barrier.settlement().await,
        Ok(SessionStoreSettlement::HandedOver)
    ));

    let mut reopened = ProviderOperationStore::open(&fixture.path)
        .await
        .expect("reopen mixed recovery SQLite");
    for (mark, expected) in [
        (
            taken,
            (
                ProviderOperationStage::MayHaveDispatched,
                ProviderOperationEffect::Unknown,
                ProviderReconciliationState::Unresolved,
            ),
        ),
        (
            never_taken,
            (
                ProviderOperationStage::Terminal,
                ProviderOperationEffect::None,
                ProviderReconciliationState::Confirmed,
            ),
        ),
    ] {
        let row = reopened
            .inspect(&mark.operation)
            .await
            .expect("read failed owner's operation")
            .expect("keep the old operation");
        assert_eq!((row.stage, row.effect, row.reconciliation_state), expected);
    }
    assert!(matches!(
        writer.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    stopped.cancel();
    lane_worker.await.expect("drain the store lane");
}
