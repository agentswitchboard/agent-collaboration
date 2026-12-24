use super::*;
use crate::{
    binding_dispatch_permit::UnknownRecovery,
    session_store_lane::{SessionStoreSettlement, SessionStoreWrite},
};
use collaboration_protocol::{
    ConversationBindingIdentity, ProviderOperationEffect as Effect, ProviderOperationKind,
    ProviderOperationStage as Stage, ProviderReconciliationState as Reconciliation, SessionId,
};
use hegel::generators as gs;
use provider_session_machines::{
    session_lifecycle_machine::{LoadAttempt, RestoreVia},
    session_owner::{
        AuthorizationTarget, DispatchResult, EffectOutcome, OwnerEffect, OwnerEvent, OwnerInput,
        OwnerMailboxEvent, SessionOwnerCommand, SessionOwnerMachine, SessionOwnerRejection,
        SessionStoreRequest, SessionStoreResult,
    },
    session_turn_machine::TurnId,
};
use reach_test_support::ReachTracker;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::sync::{
    Barrier,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_session_store::store_fixture::StoreFixture;
use switchboard_session_store_contracts::ProviderOperationAdmission;
use tokio::runtime;

#[path = "session_owner_admission_test_support.rs"]
mod admission;
use admission::{AdmissionFixture, RequestKind};

fn fixture_id(sequence: u64) -> Uuid {
    Uuid::from_u128(0x0000_0000_0000_7000_8000_0000_0000_0000 | u128::from(sequence))
}

fn fixture_registry(fixture: &StoreFixture<router_clock::ManualClock>) -> SessionOwnerRegistry {
    let capacity = NonZeroUsize::new(8).expect("owner capacity");
    SessionOwnerRegistry::new(
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        fixture.clock.clone(),
        capacity,
        capacity,
    )
}

fn current_thread_runtime() -> runtime::Runtime {
    runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("SQLite runtime")
}

async fn record_prompt(
    fixture: &StoreFixture<router_clock::ManualClock>,
    target: &SessionRef,
    operation: Uuid,
) -> OperationId {
    let id = OperationId::try_from(operation.to_string()).expect("prompt operation ID");
    let mut store = fixture.store.lock().await;
    store
        .admit(ProviderOperationAdmission {
            operation_id: id.clone(),
            operation_kind: ProviderOperationKind::ConversationPrompt,
            binding: ConversationBindingIdentity::ExternalProvider {
                binding: fixture.binding.clone(),
            },
            admitted_at_ms: 0,
        })
        .await
        .expect("persist prompt admission");
    store
        .record_target(&id, target, 0)
        .await
        .expect("persist prompt target");
    id
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FailureCut {
    BeforeMark,
    MarkedBeforeOffer,
    OfferedBeforeTake,
    Taken,
    Completed,
    LedgerUnavailable,
    SlotOmitted,
}

const FAILURE_CUTS: [FailureCut; 7] = [
    FailureCut::BeforeMark,
    FailureCut::MarkedBeforeOffer,
    FailureCut::OfferedBeforeTake,
    FailureCut::Taken,
    FailureCut::Completed,
    FailureCut::LedgerUnavailable,
    FailureCut::SlotOmitted,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RecoveryExpectation {
    NoHeldMark,
    Unsent,
    Unknown,
}

// R35/R42: absent or finished marks need no recovery. A held mark is unsent
// only when there is proof of no take.
const fn recovery_oracle(cut: FailureCut) -> RecoveryExpectation {
    match cut {
        FailureCut::BeforeMark | FailureCut::Completed => RecoveryExpectation::NoHeldMark,
        FailureCut::MarkedBeforeOffer | FailureCut::OfferedBeforeTake => {
            RecoveryExpectation::Unsent
        }
        FailureCut::Taken | FailureCut::LedgerUnavailable | FailureCut::SlotOmitted => {
            RecoveryExpectation::Unknown
        }
    }
}

struct FailedInputFixture {
    cut: FailureCut,
    input: OwnerInput,
    mark: MarkedInput,
    authorization: DispatchAuthorization,
}

impl FailedInputFixture {
    async fn seed(
        cut: FailureCut,
        index: u64,
        fixture: &StoreFixture<router_clock::ManualClock>,
        target: &SessionRef,
        session: &RegisteredSession,
    ) -> Self {
        let failed = session.owner.address.incarnation;
        let input = OwnerInput {
            generation: SessionGeneration::from_number(1),
            input: InputId::new(fixture_id(100 + index).to_string()).expect("input ID"),
            operation: fixture_id(200 + index),
            turn: TurnId(fixture_id(300 + index)),
        };
        let operation = record_prompt(fixture, target, input.operation).await;
        let mark = MarkedInput {
            input: input.input.clone(),
            operation,
        };
        if cut != FailureCut::BeforeMark {
            assert!(matches!(
                session.lane.offer(failed, SessionStoreWrite::MarkDispatch(mark.clone()))
                    .expect("accept dispatch mark").settlement().await,
                Ok(SessionStoreSettlement::Operation(row)) if row.stage == Stage::MayHaveDispatched
            ));
        }
        if cut == FailureCut::Completed {
            assert!(matches!(
                session.lane.offer(failed, SessionStoreWrite::Terminal {
                    operation: mark.operation.clone(), effect: Effect::Applied,
                    reconciliation: Reconciliation::Confirmed, stop_reason: None,
                    recovery: UnknownRecovery::Blocks, cancelled_input: None,
                }).expect("offer terminal before failure").settlement().await,
                Ok(SessionStoreSettlement::Operation(row)) if row.stage == Stage::Terminal
            ));
        }
        let authorization = DispatchAuthorization {
            incarnation: failed,
            run: input.generation,
            input_id: input.input.clone(),
            authorization_seq: index + 1,
            target: AuthorizationTarget::NewTurn,
        };
        Self {
            cut,
            input,
            mark,
            authorization,
        }
    }

    fn harness_answer(&self) -> Option<OwnerInputEvidence> {
        match self.cut {
            FailureCut::BeforeMark | FailureCut::MarkedBeforeOffer => {
                Some(OwnerInputEvidence::NeverOffered)
            }
            FailureCut::OfferedBeforeTake => Some(OwnerInputEvidence::Withdrawn {
                slots: vec![(self.authorization.clone(), SlotEvidence::Revoked)],
            }),
            FailureCut::Taken => Some(OwnerInputEvidence::Taken {
                slots: vec![(self.authorization.clone(), SlotEvidence::Taken)],
            }),
            FailureCut::LedgerUnavailable => Some(OwnerInputEvidence::NoEvidence { slots: vec![] }),
            FailureCut::SlotOmitted | FailureCut::Completed => None,
        }
    }
}

#[test]
fn v2_case2_controller_failure_replacement_and_late_results_match_oracle() {
    let runtime = current_thread_runtime();
    let mut reach = ReachTracker::new(&[
        "fail_before_offer_unsent",
        "fail_offered_withdrawn_unsent",
        "fail_after_take_unknown",
        "fail_ledger_unavailable_unknown",
        "fail_omitted_slot_unknown",
        "competing_replacement_losers_refused",
        "late_result_from_dead_incarnation_ignored",
        "contested_replacement_reads_saved_setup",
        "mixed_taken_and_unsent_inputs",
        "recovery_matches_completed_and_held_marks",
    ]);
    hegel::Hegel::new(|case| {
        let challengers = case.draw(gs::integers::<usize>().min_value(1).max_value(4));
        let input_count = case.draw(gs::integers::<u64>().min_value(1).max_value(8));
        let cuts = (0..input_count)
            .map(|_| {
                FAILURE_CUTS[case.draw(gs::integers::<usize>().max_value(FAILURE_CUTS.len() - 1))]
            })
            .collect();
        runtime.block_on(check_failed_owner(cuts, challengers, &mut reach));
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}

async fn check_failed_owner(cuts: Vec<FailureCut>, challengers: usize, reach: &mut ReachTracker) {
    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = fixture.record_session("replace-owner").await;
    let registry = fixture_registry(&fixture);
    let SessionRegistration { session, launch } =
        registry.get_or_insert(target.clone(), ConnectionEpoch(fixture_id(1)));
    let (_failed_launch, lane_task) = launch.expect("fresh owner and store lane");
    let stop = CancellationToken::new();
    let lane_worker = tokio::spawn(lane_task.run(stop.clone()));
    let old = session.owner.address;
    let mut inputs = Vec::new();
    for (index, cut) in cuts.into_iter().enumerate() {
        inputs.push(FailedInputFixture::seed(cut, index as u64, &fixture, &target, &session).await);
    }
    let asked_pre_mark: BTreeSet<_> = inputs
        .iter()
        .filter(|entry| entry.cut == FailureCut::BeforeMark)
        .map(|entry| entry.mark.input.clone())
        .collect();
    let expected_asked: BTreeSet<_> = inputs
        .iter()
        .filter(|entry| entry.cut != FailureCut::Completed)
        .map(|entry| entry.mark.input.clone())
        .collect();
    let answers: OwnerEvidence = inputs
        .iter()
        .filter_map(|entry| {
            entry
                .harness_answer()
                .map(|answer| (entry.mark.input.clone(), answer))
        })
        .collect();
    let barrier = Barrier::new(challengers);
    let evidence_reads = AtomicUsize::new(0);
    let attempts = std::thread::scope(|scope| {
        let contenders: Vec<_> = (0..challengers)
            .map(|index| {
                let (registry, target, barrier) = (&registry, &target, &barrier);
                let (evidence_reads, asked_pre_mark, expected_asked, answers) =
                    (&evidence_reads, &asked_pre_mark, &expected_asked, &answers);
                scope.spawn(move || {
                    barrier.wait();
                    registry.replace_failed_with(
                        target,
                        old.incarnation,
                        ConnectionEpoch(fixture_id(10 + index as u64)),
                        asked_pre_mark.clone(),
                        |failed, asked| {
                            evidence_reads.fetch_add(1, Ordering::SeqCst);
                            assert_eq!(failed, old.incarnation);
                            assert_eq!(asked, expected_asked);
                            answers.clone()
                        },
                    )
                })
            })
            .collect();
        contenders
            .into_iter()
            .map(|thread| thread.join().expect("replacement contender"))
            .collect::<Vec<_>>()
    });
    let mut winner = None;
    let mut losers = 0;
    for attempt in attempts {
        match attempt {
            Ok(settlement) => assert!(
                winner.replace(settlement).is_none(),
                "one replacement may win"
            ),
            Err(SessionOwnerRegistryError::Replaced) => losers += 1,
            Err(error) => panic!("wrong replacement refusal: {error:?}"),
        }
    }
    let settled = winner.expect("a challenger replaced the failed owner");
    assert_eq!(evidence_reads.load(Ordering::SeqCst), 1);
    assert_eq!(losers, challengers - 1);
    if challengers > 1 {
        reach.mark("competing_replacement_losers_refused");
    }

    let new = settled.replacement.owner.address;
    assert_ne!(new.incarnation, old.incarnation);
    let registered = registry.session(&target).expect("registered replacement");
    assert_eq!(registered.owner.address, new);
    assert_eq!(settled.slot_evidence, answers);
    let expected: Vec<_> = inputs
        .iter()
        .filter_map(|entry| match recovery_oracle(entry.cut) {
            RecoveryExpectation::NoHeldMark => None,
            RecoveryExpectation::Unsent => Some(FailedOwnerInput::KnownUnsent(entry.mark.clone())),
            RecoveryExpectation::Unknown => {
                Some(FailedOwnerInput::PotentiallyApplied(entry.mark.clone()))
            }
        })
        .collect();
    assert_eq!(settled.inputs, expected);
    if !expected.is_empty()
        && inputs
            .iter()
            .any(|entry| entry.cut == FailureCut::Completed)
    {
        reach.mark("recovery_matches_completed_and_held_marks");
    }
    assert!(matches!(
        session.lane.read_setup(old.incarnation),
        Err(SessionStoreOfferError::Replaced)
    ));
    for (_, ticket) in settled.handover.cleanups {
        assert!(matches!(
            ticket.settlement().await,
            Ok(SessionStoreSettlement::Operation(_))
        ));
    }
    assert!(matches!(
        settled.handover.barrier.settlement().await,
        Ok(SessionStoreSettlement::HandedOver)
    ));
    assert_recovered_rows(&fixture, &inputs, reach).await;

    let mut machine = SessionOwnerMachine::new(new);
    let snapshot = machine.snapshot();
    for entry in inputs {
        for event in [
            OwnerEvent::Store(SessionStoreResult::Dispatch {
                input: entry.input,
                outcome: EffectOutcome::Applied,
            }),
            OwnerEvent::Dispatch(DispatchResult::Taken(entry.authorization)),
        ] {
            assert!(matches!(
                machine.handle(OwnerMailboxEvent { owner: old, event }, 0),
                Err(SessionOwnerRejection::IgnoredLate)
            ));
            assert_eq!(machine.snapshot(), snapshot);
        }
    }
    reach.mark("late_result_from_dead_incarnation_ignored");
    let attempt = LoadAttempt(fixture_id(99));
    let outbox = machine
        .handle(
            OwnerMailboxEvent {
                owner: new,
                event: OwnerEvent::Command(SessionOwnerCommand::Restore {
                    attempt,
                    via: RestoreVia::Load,
                }),
            },
            0,
        )
        .expect("successor admits new restore work");
    assert!(outbox.effects.iter().any(|effect| matches!(effect,
        OwnerEffect::Store(SessionStoreRequest::ReadRestoreSetup(run)) if run.attempt == attempt)));
    let read = session
        .lane
        .read_setup(new.incarnation)
        .expect("successor can enqueue setup");
    assert!(
        matches!(read.settlement().await, Ok(SessionStoreSettlement::Setup(Some(record)))
        if record.target == target && record.resume.requested_mode.as_deref() == Some("original"))
    );
    if challengers > 1 {
        reach.mark("contested_replacement_reads_saved_setup");
    }

    stop.cancel();
    lane_worker.await.expect("drain the store lane");
}

async fn assert_recovered_rows(
    fixture: &StoreFixture<router_clock::ManualClock>,
    inputs: &[FailedInputFixture],
    reach: &mut ReachTracker,
) {
    let mut reopened = ProviderOperationStore::open(&fixture.path)
        .await
        .expect("reopen recovery SQLite");
    for entry in inputs {
        let observed = reopened
            .inspect(&entry.mark.operation)
            .await
            .expect("read recovered operation")
            .expect("keep operation history");
        let expected = match recovery_oracle(entry.cut) {
            RecoveryExpectation::Unsent => {
                (Stage::Terminal, Effect::None, Reconciliation::Confirmed)
            }
            RecoveryExpectation::Unknown => (
                Stage::MayHaveDispatched,
                Effect::Unknown,
                Reconciliation::Unresolved,
            ),
            RecoveryExpectation::NoHeldMark if entry.cut == FailureCut::Completed => {
                (Stage::Terminal, Effect::Applied, Reconciliation::Confirmed)
            }
            RecoveryExpectation::NoHeldMark => {
                (Stage::Admitted, Effect::None, Reconciliation::Unresolved)
            }
        };
        assert_eq!(
            (
                observed.stage,
                observed.effect,
                observed.reconciliation_state
            ),
            expected,
            "{:?}",
            entry.cut
        );
        match entry.cut {
            FailureCut::MarkedBeforeOffer => reach.mark("fail_before_offer_unsent"),
            FailureCut::OfferedBeforeTake => reach.mark("fail_offered_withdrawn_unsent"),
            FailureCut::Taken => reach.mark("fail_after_take_unknown"),
            FailureCut::LedgerUnavailable => reach.mark("fail_ledger_unavailable_unknown"),
            FailureCut::SlotOmitted => reach.mark("fail_omitted_slot_unknown"),
            FailureCut::BeforeMark | FailureCut::Completed => {}
        }
    }
    if inputs.iter().any(|entry| entry.cut == FailureCut::Taken)
        && inputs
            .iter()
            .any(|entry| recovery_oracle(entry.cut) == RecoveryExpectation::Unsent)
    {
        reach.mark("mixed_taken_and_unsent_inputs");
    }
}

#[derive(Clone, Copy)]
enum LookupRequest {
    UpdateKnown(usize),
    Missing(u8, RequestKind),
    Removed(RequestKind),
}

#[test]
fn v2_case4_unknown_session_requests_refused_and_store_unchanged() {
    let runtime = current_thread_runtime();
    let mut reach = ReachTracker::new(&[
        "known_session_found",
        "unknown_session_refused",
        "unknown_after_remove_refused",
        "store_unchanged_after_unknown",
        "known_session_mutates_only_own_records",
        "multiple_unknown_ids_distinct",
        "unknown_prompt_refused",
        "unknown_load_refused",
        "unknown_close_refused",
        "unknown_settings_set_refused",
    ]);
    hegel::Hegel::new(|case| {
        let length = case.draw(gs::integers::<u8>().min_value(1).max_value(12));
        let requests = (0..length)
            .map(|_| match case.draw(gs::integers::<u8>().max_value(3)) {
                0 => LookupRequest::UpdateKnown(0),
                1 => LookupRequest::UpdateKnown(1),
                2 => LookupRequest::Missing(
                    case.draw(gs::integers::<u8>()),
                    RequestKind::draw(&case),
                ),
                _ => LookupRequest::Removed(RequestKind::draw(&case)),
            })
            .collect();
        runtime.block_on(check_session_lookups(requests, &mut reach));
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}

async fn check_session_lookups(requests: Vec<LookupRequest>, reach: &mut ReachTracker) {
    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let targets = [
        fixture.record_session("known-a").await,
        fixture.record_session("known-b").await,
    ];
    let removed = fixture.record_session("removed-owner").await;
    let admission = AdmissionFixture::start(&fixture).await;
    let door = &admission.door;
    let expected_owners = targets.each_ref().map(|target| {
        door.open(target.clone(), Default::default())
            .expect("known owner")
    });
    door.open(removed.clone(), Default::default())
        .expect("owner before removal");
    admission.remove_record(&fixture, &removed).await;

    let mut sqlite = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&fixture.path)
            .read_only(true),
    )
    .await
    .expect("independent SQLite reader");
    let mut observed_missing = BTreeSet::new();
    for (step, request) in requests.into_iter().enumerate() {
        let before = read_lookup_rows(&mut sqlite).await;
        let (target, kind) = match request {
            LookupRequest::UpdateKnown(index) => {
                let target = &targets[index];
                let address = door.existing(target).expect("known door address");
                assert!(Arc::ptr_eq(&address, &expected_owners[index]));
                let owner = door
                    .registry_for_test()
                    .session(target)
                    .expect("supervisor registry owner");
                assert_eq!(owner.owner.address, address.snapshots().borrow().owner);
                reach.mark("known_session_found");
                let operation =
                    record_prompt(&fixture, target, fixture_id(100 + step as u64)).await;
                admission
                    .assert_known_prompt(target, operation.clone())
                    .await;
                update_known_owner(
                    &fixture,
                    target,
                    owner,
                    operation,
                    step as u64,
                    before,
                    &mut sqlite,
                )
                .await;
                reach.mark("known_session_mutates_only_own_records");
                continue;
            }
            LookupRequest::Missing(index, kind) => (
                SessionRef {
                    endpoint: fixture.binding.endpoint.clone(),
                    session_id: SessionId::try_from(format!("absent-{index}")).expect("unknown ID"),
                },
                kind,
            ),
            LookupRequest::Removed(kind) => (removed.clone(), kind),
        };
        admission.assert_not_found(&target, kind).await;
        assert!(door.registry_for_test().session(&target).is_none());
        assert!(door.existing(&target).is_none());
        assert_eq!(read_lookup_rows(&mut sqlite).await, before);
        reach.mark(kind.reach_label());
        reach.mark("store_unchanged_after_unknown");
        if matches!(request, LookupRequest::Removed(_)) {
            reach.mark("unknown_after_remove_refused");
        } else {
            reach.mark("unknown_session_refused");
            observed_missing.insert(target);
        }
    }
    if observed_missing.len() >= 2 {
        reach.mark("multiple_unknown_ids_distinct");
    }
    admission.shutdown().await;
}

async fn update_known_owner(
    fixture: &StoreFixture<router_clock::ManualClock>,
    target: &SessionRef,
    owner: RegisteredSession,
    operation: OperationId,
    step: u64,
    before: LookupRows,
    sqlite: &mut SqliteConnection,
) {
    let mark = MarkedInput {
        input: InputId::new(fixture_id(200 + step).to_string()).expect("input ID"),
        operation: operation.clone(),
    };
    let incarnation = owner.owner.address.incarnation;
    assert!(matches!(
        owner.lane.offer(incarnation, SessionStoreWrite::MarkDispatch(mark))
            .expect("known owner can mark work").settlement().await,
        Ok(SessionStoreSettlement::Operation(row)) if row.target.as_ref() == Some(target)
            && row.operation_id == operation && row.stage == Stage::MayHaveDispatched
    ));
    let mode = format!("mode-{step}");
    assert!(matches!(
        owner
            .lane
            .offer(incarnation, SessionStoreWrite::SaveMode(mode.clone()))
            .expect("known owner can update its own setup")
            .settlement()
            .await,
        Ok(SessionStoreSettlement::ModeSaved)
    ));
    let mut after = read_lookup_rows(sqlite).await;
    assert!(after.operations.remove(operation.as_str()).is_some());
    assert_eq!(after.operations, before.operations);
    let key = String::from(target.session_id.clone());
    let mut before_sessions = before.sessions;
    let prior = before_sessions.remove(&key).expect("existing known setup");
    let current = after.sessions.remove(&key).expect("updated known setup");
    assert_ne!(current, prior);
    assert_eq!(after.sessions, before_sessions);
    let saved = fixture
        .store
        .lock()
        .await
        .session_record(target)
        .await
        .expect("read updated setup")
        .expect("saved setup exists");
    assert_eq!(saved.resume.requested_mode, Some(mode));
}

#[derive(Debug, Eq, PartialEq)]
struct LookupRows {
    operations: BTreeMap<String, String>,
    sessions: BTreeMap<String, String>,
}

async fn read_lookup_rows(sqlite: &mut SqliteConnection) -> LookupRows {
    // Capture raw column values and every row. The original JSON strings are
    // included verbatim as values, so decoding cannot hide a write.
    let operations = sqlx::query_as::<_, (String, String)>(
        "SELECT operation_id, json_array(operation_kind, binding_json, target_service_id,
         target_endpoint_id, target_session_id, stage, effect, reconciliation_state,
         admitted_at_ms, dispatched_at_ms, terminal_at_ms, terminal_stop_reason, updated_at_ms,
         antigravity_account_id) FROM provider_operations",
    )
    .fetch_all(&mut *sqlite)
    .await
    .expect("snapshot of operation rows")
    .into_iter()
    .collect();
    let sessions = sqlx::query_as::<_, (String, String)>(
        "SELECT target_session_id, json_array(target_service_id, target_endpoint_id,
         working_directory, requested_policy_json, created_by_json, approver_json, updated_at_ms,
         requested_mode, work_roots_json, scratch_folder, antigravity_account_id,
         registration_phase, registration_attachment_json, registration_launch_json,
         central_session_id, central_settlement_json)
         FROM provider_session_records",
    )
    .fetch_all(sqlite)
    .await
    .expect("snapshot of saved setup rows")
    .into_iter()
    .collect();
    LookupRows {
        operations,
        sessions,
    }
}
