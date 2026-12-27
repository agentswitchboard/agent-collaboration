//! Change 2–5 Hegel property test (without a host, without a clock):
//! Real 96-slot `SocketMacCallState` + 64-slot typed-call queue, 128 endings from one session end
//! (28 generated cases so the suite stays under 25 s), random answer order, `HolderNotReady`,
//! silent (`AnswerLost`) Mac answers, random store read failures, interleaved parent notices, and
//! random mid-flight socket loss + reconnect.
//! Proves: at every idle point of the executor, while an ending is owed and the socket is alive,
//! something is under way (in-flight call, active run/mark, or open retry pause); every ending
//! arrives once (confirmed ones never re-offered), never two recovery runs at once
//! (`peak_recovery_runs <= 1`), never more than 8 open endings (`peak_held_endings <= 8`), and
//! bounded termination on a single-thread executor with zero wall-clock timers.

#[path = "approval_saturation_hegel_transport.rs"]
mod transport;

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use approval_request_protocol::{RegisterRunReply, RouterRunId};
use fleet_approvals::{CommittedApprovalEffects, complete_approval_commit};
use hegel::{Hegel, Settings, TestCase, generators as gs};
use workspace_ids::ApprovalRequestId;

use self::transport::{
    EndSessionLoan, FaultyStoreTx, HegelLedgerTransport, MacAnswerMode, SeedBurstLoan,
    SharedLedgerTransport,
};
use crate::{
    approval_delivery::ApprovalDelivery,
    approval_dispatch::{ApprovalLinkApplication, HolderApplied, HolderCommand, HolderReply},
    composition_test_store::{CompositionStore, CountingIds, FixedClock},
};

#[derive(Default)]
struct CampaignCoverage {
    saw_saturation: AtomicBool,
    saw_typed_call_cap: AtomicBool,
    saw_deferred: AtomicBool,
    saw_not_ready: AtomicBool,
    saw_silent: AtomicBool,
    saw_read_failure: AtomicBool,
    saw_retry_pause: AtomicBool,
    saw_drop: AtomicBool,
    saw_no_drop: AtomicBool,
}

async fn run_one_hegel_case(
    answer_picks: &[u16],
    fault_roll: &[u8],
    notice_at: &[u16],
    drop_at: Option<u16>,
    fail_read_at: Option<usize>,
    preoccupy_ledger: bool,
    coverage: &CampaignCoverage,
) {
    const ENDINGS: usize = 128;
    const NOTICES: usize = 4;

    let store = Arc::new(CompositionStore::open().await);
    let machine = store.machine().await;
    let (parent_id, parent_secret) = store
        .register_session(&machine, "parent-hegel", 1, 1_000)
        .await;
    let (ending_session, _) = store
        .register_delegate_session(
            &machine,
            "child-end-hegel",
            &parent_id,
            parent_secret.clone(),
            2,
            1_100,
        )
        .await;
    let (notice_session, _) = store
        .register_delegate_session(
            &machine,
            "child-notice-hegel",
            &parent_id,
            parent_secret,
            3,
            1_200,
        )
        .await;
    let run: RouterRunId = "019ac19f-aa00-7000-8000-00000000b301".parse().unwrap();

    let transactions = Arc::new(FaultyStoreTx::no_fault(Arc::clone(&store)));
    let app = ApprovalLinkApplication {
        transactions: Arc::clone(&transactions),
        clock: Arc::new(FixedClock(2_000)),
        ids: Arc::new(CountingIds::default()),
    };
    let registered = app
        .apply_holder(machine.clone(), run.clone(), HolderCommand::Register)
        .await
        .unwrap();
    assert!(matches!(
        registered,
        HolderApplied::Answer {
            reply: HolderReply::Register(RegisterRunReply::Registered {}),
            ..
        }
    ));

    let expected_ids: BTreeSet<ApprovalRequestId> = {
        let mut loan = store.loan().await;
        let (_, ids) = complete_approval_commit(SeedBurstLoan {
            loan: &mut loan,
            machine: machine.clone(),
            run: run.clone(),
            ending_session: ending_session.clone(),
            notice_session,
            ending_count: ENDINGS,
            notice_count: NOTICES,
        })
        .await
        .unwrap();
        loan.commit().await;
        ids.into_iter().collect()
    };

    store.end_session(&machine, &ending_session, 3_500).await;
    let burst_offers: CommittedApprovalEffects = {
        let mut loan = store.loan().await;
        let (proof, pending) = complete_approval_commit(EndSessionLoan {
            loan: &mut loan,
            machine: machine.clone(),
            ending_session,
        })
        .await
        .unwrap();
        loan.commit().await;
        pending.release(&proof).unwrap()
    };
    assert_eq!(burst_offers.endings.len(), ENDINGS);

    if let Some(on_call) = fail_read_at {
        transactions.arm_single_failure(on_call);
    }

    let transport = Arc::new(HegelLedgerTransport::new(machine.clone(), run.clone()));
    let delivery = ApprovalDelivery {
        application: app,
        transport: Arc::new(SharedLedgerTransport(Arc::clone(&transport))),
    };
    assert!(transport.delivery.set(delivery.clone()).is_ok());
    let first_socket = transport.current_rounds().unwrap();
    // On half the cases, pre-occupy 32 in-flight ledger slots (released after the first
    // ending completes) so 32 + 64 typed calls hits the 96-slot ledger cap while the other
    // half hits the 64-slot typed-call cap directly.
    let mut preclaimed = if preoccupy_ledger {
        (0_u16..32)
            .filter_map(|ordinal| {
                let dummy: ApprovalRequestId =
                    format!("019ac19f-aa00-7000-8000-00000009{ordinal:04x}")
                        .parse()
                        .unwrap();
                transport
                    .claim_guarded_ending(dummy)
                    .map(|attempt| transport.attach_transport_to_attempt(attempt))
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            transport.spawn_driver_task(delivery.offer_all(burst_offers));
            let mut sockets = vec![first_socket];
            let mut answered_endings = 0_usize;
            let mut answered_before_drop = BTreeSet::new();
            let mut answered_after_drop = BTreeSet::new();
            let mut faulted_once = BTreeSet::new();
            let mut dropped = false;
            let mut pass2_started = false;
            let mut pick_cursor = 0_usize;
            let mut fault_cursor = 0_usize;
            let mut notice_cursor = 0_usize;

            loop {
                while notice_cursor < notice_at.len()
                    && usize::from(notice_at[notice_cursor]) <= answered_endings
                {
                    notice_cursor += 1;
                    transport.spawn_socket_task(
                        delivery
                            .clone()
                            .recover_notices_after_announcement(machine.clone()),
                    );
                }
                if !dropped && drop_at.is_some_and(|at| answered_endings >= usize::from(at)) {
                    dropped = true;
                    let old_socket = transport.drop_socket().await;
                    if let Some(old) = old_socket {
                        assert!(!old.has_recovery_due());
                        assert!(old.peak_recovery_runs() <= 1);
                        assert!(old.peak_held_endings() <= 8);
                    }
                    let fresh = transport.reconnect();
                    pass2_started = false;
                    sockets.push(fresh);
                    transport.spawn_socket_task(delivery.clone().recover_round(
                        machine.clone(),
                        Some(run.clone()),
                        true,
                    ));
                }

                let notified = transport.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();

                if transport.in_flight_len() > 0 {
                    let pick = usize::from(answer_picks[pick_cursor % answer_picks.len()]);
                    pick_cursor += 1;
                    let roll = fault_roll[fault_cursor % fault_roll.len()];
                    fault_cursor += 1;
                    let (received_id, mode) = transport.answer_random_with_mode(pick, |id| {
                        // Only inject HolderNotReady / Silent before Pass 2 starts; Pass 2
                        // intentionally stops after a second failure and waits for renewal.
                        if !pass2_started && faulted_once.len() < 12 && !faulted_once.contains(id)
                        {
                            if roll == 0 {
                                faulted_once.insert(id.clone());
                                return MacAnswerMode::HolderNotReady;
                            }
                            if roll == 1 {
                                faulted_once.insert(id.clone());
                                return MacAnswerMode::Silent;
                            }
                        }
                        MacAnswerMode::Received
                    });
                    match mode {
                        Some(MacAnswerMode::HolderNotReady) => {
                            coverage.saw_not_ready.store(true, Ordering::SeqCst);
                        }
                        Some(MacAnswerMode::Silent) => {
                            coverage.saw_silent.store(true, Ordering::SeqCst);
                        }
                        Some(MacAnswerMode::Received) | None => {}
                    }
                    if let Some(id) = received_id {
                        if !preclaimed.is_empty() {
                            preclaimed.clear();
                        }
                        answered_endings += 1;
                        if dropped {
                            assert!(
                                answered_after_drop.insert(id.clone()),
                                "ending {id} answered more than once after reconnect"
                            );
                        } else {
                            assert!(
                                answered_before_drop.insert(id.clone()),
                                "ending {id} answered more than once before drop"
                            );
                        }
                    }
                    continue;
                }
                if transport.open_retry_waits() > 0 {
                    if transport.release_retry_waits() > 0 {
                        pass2_started = true;
                        transactions.disarm_failure();
                        coverage.saw_retry_pause.store(true, Ordering::SeqCst);
                    }
                    continue;
                }
                if transport.all_tasks_finished() {
                    let owed = store
                        .count(
                            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'",
                        )
                        .await;
                    let socket_alive = transport.current_rounds();
                    if owed > 0
                        && let Some(rounds) = socket_alive
                    {
                        assert!(
                            !rounds.is_idle(),
                            "invariant violated at idle point: {owed} endings owed on live socket with nothing under way"
                        );
                    }
                    assert_eq!(
                        owed, 0,
                        "executor became idle with {owed} endings still owed"
                    );
                    break;
                }
                notified.await;
            }
            transport.join_driver_tasks().await;
            transport.join_socket_tasks().await;
            for socket in &sockets {
                assert!(
                    socket.peak_recovery_runs() <= 1,
                    "two recovery runs ran at once: peak={}",
                    socket.peak_recovery_runs()
                );
                assert!(
                    socket.peak_held_endings() <= 8,
                    "more than one page of endings held: peak={}",
                    socket.peak_held_endings()
                );
            }
            if !dropped {
                assert_eq!(answered_before_drop, expected_ids);
            } else {
                let combined: BTreeSet<_> = answered_before_drop
                    .union(&answered_after_drop)
                    .cloned()
                    .collect();
                assert_eq!(combined, expected_ids);
            }
        })
        .await;

    if transport.saw_saturation.load(Ordering::SeqCst) {
        coverage.saw_saturation.store(true, Ordering::SeqCst);
    }
    if transport.saw_typed_call_cap.load(Ordering::SeqCst) {
        coverage.saw_typed_call_cap.store(true, Ordering::SeqCst);
    }
    if transport.saw_deferred_recovery.load(Ordering::SeqCst) {
        coverage.saw_deferred.store(true, Ordering::SeqCst);
    }
    if transactions.saw_read_failure.load(Ordering::SeqCst) {
        coverage.saw_read_failure.store(true, Ordering::SeqCst);
    }
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'")
            .await,
        0
    );
    assert_eq!(
        store
            .count(
                "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='received_by_holder'"
            )
            .await,
        i64::try_from(ENDINGS).unwrap()
    );
}

#[test]
fn hegel_128_endings_96_ledger_64_calls_idle_invariant_and_socket_loss() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let coverage = CampaignCoverage::default();

    Hegel::new(|case: TestCase| {
        let picks = case.draw(gs::vecs(gs::integers::<u16>()).min_size(16).max_size(64));
        let fault_roll = case.draw(
            gs::vecs(gs::integers::<u8>().min_value(0).max_value(19))
                .min_size(16)
                .max_size(64),
        );
        let mut notice_at = case.draw(
            gs::vecs(gs::integers::<u16>().min_value(0).max_value(110))
                .min_size(1)
                .max_size(4),
        );
        notice_at.sort_unstable();
        let should_drop = case.draw(gs::booleans());
        let preoccupy_ledger = case.draw(gs::booleans());
        let fail_read_at = if case.draw(gs::booleans()) {
            Some(usize::from(
                case.draw(gs::integers::<u8>().min_value(1).max_value(18)),
            ))
        } else {
            None
        };
        let drop_at = if should_drop {
            coverage.saw_drop.store(true, Ordering::SeqCst);
            Some(case.draw(gs::integers::<u16>().min_value(1).max_value(110)))
        } else {
            coverage.saw_no_drop.store(true, Ordering::SeqCst);
            None
        };
        runtime.block_on(run_one_hegel_case(
            &picks,
            &fault_roll,
            &notice_at,
            drop_at,
            fail_read_at,
            preoccupy_ledger,
            &coverage,
        ));
    })
    .settings(Settings::new().test_cases(28).seed(Some(261)))
    .run();

    assert!(
        coverage.saw_saturation.load(Ordering::SeqCst),
        "campaign must hit 96-slot saturation"
    );
    assert!(
        coverage.saw_typed_call_cap.load(Ordering::SeqCst),
        "campaign must hit 64-slot typed-call cap"
    );
    assert!(
        coverage.saw_deferred.load(Ordering::SeqCst),
        "campaign must defer recovery while active"
    );
    assert!(
        coverage.saw_not_ready.load(Ordering::SeqCst),
        "campaign must exercise HolderNotReady replies"
    );
    assert!(
        coverage.saw_silent.load(Ordering::SeqCst),
        "campaign must exercise silent (AnswerLost) replies"
    );
    assert!(
        coverage.saw_read_failure.load(Ordering::SeqCst),
        "campaign must exercise store read failure recovery"
    );
    assert!(
        coverage.saw_retry_pause.load(Ordering::SeqCst),
        "campaign must exercise the 1 s retry pause and second pass"
    );
    assert!(
        coverage.saw_drop.load(Ordering::SeqCst),
        "campaign must exercise mid-flight socket loss"
    );
    assert!(
        coverage.saw_no_drop.load(Ordering::SeqCst),
        "campaign must exercise full live-link delivery"
    );
}

/// Change 3 Finding 1: a second connection H that frees a place on socket P via `reclaim_settled`
/// returns immediately and can drop/abort without interrupting socket P's own recovery run.
#[test]
fn peer_connection_drop_does_not_abort_first_sockets_recovery_run() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        const ENDINGS: usize = 120;
        let store = Arc::new(CompositionStore::open().await);
        let machine = store.machine().await;
        let (parent_id, parent_secret) = store
            .register_session(&machine, "parent-f1", 1, 1_000)
            .await;
        let (ending_session, _) = store
            .register_delegate_session(
                &machine,
                "child-f1",
                &parent_id,
                parent_secret.clone(),
                2,
                1_100,
            )
            .await;
        let (notice_session, _) = store
            .register_delegate_session(&machine, "notice-f1", &parent_id, parent_secret, 3, 1_200)
            .await;
        let run: RouterRunId = "019ac19f-aa00-7000-8000-00000000b311".parse().unwrap();
        let app = ApprovalLinkApplication {
            transactions: Arc::new(FaultyStoreTx::no_fault(Arc::clone(&store))),
            clock: Arc::new(FixedClock(2_000)),
            ids: Arc::new(CountingIds::default()),
        };
        let _ = app
            .apply_holder(machine.clone(), run.clone(), HolderCommand::Register)
            .await
            .unwrap();
        let expected: BTreeSet<_> = {
            let mut loan = store.loan().await;
            let (_, ids) = complete_approval_commit(SeedBurstLoan {
                loan: &mut loan,
                machine: machine.clone(),
                run: run.clone(),
                ending_session: ending_session.clone(),
                notice_session,
                ending_count: ENDINGS,
                notice_count: 0,
            })
            .await
            .unwrap();
            loan.commit().await;
            ids.into_iter().collect()
        };
        store.end_session(&machine, &ending_session, 3_500).await;
        {
            let mut loan = store.loan().await;
            let _ = complete_approval_commit(EndSessionLoan {
                loan: &mut loan,
                machine: machine.clone(),
                ending_session,
            })
            .await
            .unwrap();
            loan.commit().await;
        }

        let transport = Arc::new(HegelLedgerTransport::new(machine.clone(), run.clone()));
        let delivery = ApprovalDelivery {
            application: app,
            transport: Arc::new(SharedLedgerTransport(Arc::clone(&transport))),
        };
        assert!(transport.delivery.set(delivery.clone()).is_ok());
        let socket_p = transport.current_rounds().unwrap();

        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                // Fill all 96 ledger slots on socket P with dummy claims and saturate it.
                let mut guards = Vec::new();
                for i in 1..=96_u16 {
                    let id: ApprovalRequestId = format!("019ac19f-aa00-7000-8000-00000009{i:04x}")
                        .parse()
                        .unwrap();
                    let guard = transport.claim_guarded_ending(id).unwrap();
                    guards.push(transport.attach_transport_to_attempt(guard));
                }
                let sat_id: ApprovalRequestId =
                    "019ac19f-aa00-7000-8000-000000099999".parse().unwrap();
                transport.saturate_with_dummy(sat_id);

                // Connection H runs a reclaim/drop on P that frees one slot, then H's task ends
                // and is immediately dropped/aborted while P's recovery run keeps going on P.
                // Hold the other 95 guards until P's first pass admits 1 ending and meets "full"
                // on the rest, then answer that ending with HolderNotReady so the pass delivers
                // nothing and enters the 1 s retry pause when the remaining guards release.
                transport.saw_saturation.store(false, Ordering::SeqCst);
                let (freed_tx, freed_rx) = tokio::sync::oneshot::channel();
                let peer_transport = Arc::clone(&transport);
                let first_guard = guards.remove(0);
                let peer_h_task = tokio::task::spawn_local(async move {
                    drop(first_guard);
                    let _ = freed_tx.send(());
                    let _ = peer_transport.in_flight_len();
                    std::future::pending::<()>().await;
                });
                freed_rx.await.unwrap();
                peer_h_task.abort();
                let _ = peer_h_task.await;

                loop {
                    let notified = transport.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if transport.in_flight_len() > 0
                        && transport.saw_saturation.load(Ordering::SeqCst)
                    {
                        break;
                    }
                    notified.await;
                }
                let (received, mode) =
                    transport.answer_random_with_mode(0, |_| MacAnswerMode::HolderNotReady);
                assert!(received.is_none());
                assert_eq!(mode, Some(MacAnswerMode::HolderNotReady));

                // Release remaining dummy guards: marks recovery_due on P's active run while the
                // zero-delivery full pass finishes and enters wait_for_retry.
                drop(guards);
                loop {
                    let notified = transport.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if transport.open_retry_waits() > 0 {
                        break;
                    }
                    assert!(
                        !transport.all_socket_tasks_finished(),
                        "recovery ended without pausing after a zero-delivery full pass"
                    );
                    notified.await;
                }
                assert_eq!(transport.release_retry_waits(), 1);

                let mut seen = BTreeSet::new();
                loop {
                    let notified = transport.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if let Some(id) = transport.answer_random(0) {
                        assert!(seen.insert(id));
                        continue;
                    }
                    if transport.open_retry_waits() > 0 {
                        let _ = transport.release_retry_waits();
                        continue;
                    }
                    if transport.all_socket_tasks_finished() {
                        break;
                    }
                    notified.await;
                }
                transport.join_socket_tasks().await;
                assert_eq!(seen, expected);
                assert_eq!(socket_p.peak_recovery_runs(), 1);
                assert!(socket_p.peak_held_endings() <= 8);
            })
            .await;

        assert_eq!(
            store
                .count(
                    "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'"
                )
                .await,
            0
        );
    });
}

/// Change 3 Finding 2: a dropped attempt that frees the last place in a full 96-slot ledger
/// starts recovery synchronously from `Drop` so all remaining owed endings still arrive.
#[test]
fn dropped_attempt_freeing_last_place_starts_recovery_and_delivers_rest() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        const ENDINGS: usize = 40;
        let store = Arc::new(CompositionStore::open().await);
        let machine = store.machine().await;
        let (parent_id, parent_secret) = store
            .register_session(&machine, "parent-f2", 1, 1_000)
            .await;
        let (ending_session, _) = store
            .register_delegate_session(
                &machine,
                "child-f2",
                &parent_id,
                parent_secret.clone(),
                2,
                1_100,
            )
            .await;
        let (notice_session, _) = store
            .register_delegate_session(&machine, "notice-f2", &parent_id, parent_secret, 3, 1_200)
            .await;
        let run: RouterRunId = "019ac19f-aa00-7000-8000-00000000b312".parse().unwrap();
        let app = ApprovalLinkApplication {
            transactions: Arc::new(FaultyStoreTx::no_fault(Arc::clone(&store))),
            clock: Arc::new(FixedClock(2_000)),
            ids: Arc::new(CountingIds::default()),
        };
        let _ = app
            .apply_holder(machine.clone(), run.clone(), HolderCommand::Register)
            .await
            .unwrap();
        let expected: BTreeSet<_> = {
            let mut loan = store.loan().await;
            let (_, ids) = complete_approval_commit(SeedBurstLoan {
                loan: &mut loan,
                machine: machine.clone(),
                run: run.clone(),
                ending_session: ending_session.clone(),
                notice_session,
                ending_count: ENDINGS,
                notice_count: 0,
            })
            .await
            .unwrap();
            loan.commit().await;
            ids.into_iter().collect()
        };
        store.end_session(&machine, &ending_session, 3_500).await;
        {
            let mut loan = store.loan().await;
            let _ = complete_approval_commit(EndSessionLoan {
                loan: &mut loan,
                machine: machine.clone(),
                ending_session,
            })
            .await
            .unwrap();
            loan.commit().await;
        }

        let transport = Arc::new(HegelLedgerTransport::new(machine.clone(), run.clone()));
        let delivery = ApprovalDelivery {
            application: app,
            transport: Arc::new(SharedLedgerTransport(Arc::clone(&transport))),
        };
        assert!(transport.delivery.set(delivery.clone()).is_ok());

        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let mut guards = Vec::new();
                for i in 1..=96_u16 {
                    let id: ApprovalRequestId = format!("019ac19f-aa00-7000-8000-00000008{i:04x}")
                        .parse()
                        .unwrap();
                    let guard = transport.claim_guarded_ending(id).unwrap();
                    guards.push(transport.attach_transport_to_attempt(guard));
                }
                let sat_id: ApprovalRequestId =
                    "019ac19f-aa00-7000-8000-000000089999".parse().unwrap();
                transport.saturate_with_dummy(sat_id);

                // Drop ONLY the last guard without calling `finish` or `.await`: its `Drop` must
                // start recovery on the socket's task list, and releasing the rest delivers all 40.
                let last_guard = guards.pop().unwrap();
                drop(last_guard);
                loop {
                    let notified = transport.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if transport.in_flight_len() > 0 {
                        break;
                    }
                    assert!(
                        !transport.all_socket_tasks_finished(),
                        "dropping the last guard ended recovery without offering an ending"
                    );
                    notified.await;
                }
                drop(guards);

                let mut seen = BTreeSet::new();
                loop {
                    let notified = transport.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if let Some(id) = transport.answer_random(0) {
                        assert!(seen.insert(id));
                        continue;
                    }
                    if transport.open_retry_waits() > 0 {
                        let _ = transport.release_retry_waits();
                        continue;
                    }
                    if transport.all_socket_tasks_finished() {
                        break;
                    }
                    notified.await;
                }
                transport.join_socket_tasks().await;
                assert_eq!(seen, expected);
            })
            .await;

        assert_eq!(
            store
                .count(
                    "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'"
                )
                .await,
            0
        );
    });
}
